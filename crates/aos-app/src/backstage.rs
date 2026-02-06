//! The File menu: the start page, the template gallery, the file browser,
//! printing, export, the Info page that says what the workbook holds, the
//! account, About and Options.
//!
//! One view, `Backstage`, holds every page's local state (the fields being
//! typed into, the folder being browsed, the print settings). A page starts
//! afresh whenever it is shown, which is what `enter` does: it runs whenever
//! the page changes or the File menu is opened again.
//!
//! The print preview is drawn from the same page cuts the PDF writer is given
//! (`aos_core::print::paginate`), so the pages on screen are the pages that
//! print.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use aos_core::print::{Margins, PageCut, Paper, PrintSetup};
use alterion_shell::backstage::{
    About, AttributionGroup, Typed, confirmation, ending_with, field, field_row, fill, hint, info_alert, info_card,
    kilobytes, labelled, link_button, opt_aside, opt_check, opt_head, opt_note, plural, read_only, sep, setting,
    stat_tiles, sub, title,
};
use aos_core::{Book, FileFormat};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, Image, MouseButton, ScrollHandle,
    SharedString, Stateful, Subscription, Window, div, img, point, prelude::*, px, uniform_list,
};

use crate::controls::{Button, Choice, Scrollbar, Select, TextInput, TextInputEvent};
use crate::keymap::Action;
use crate::state::{
    AppState, BackstagePage, Dialog, Edit, OptionsPage, PendingAction, UNTITLED, Working, documents_dir,
};
use crate::theme::{ActiveTheme, metrics};
use crate::workspace::Shared;

/// Every ending a workbook file can have here, read or written.
const WORKBOOK_ENDINGS: [&str; 7] = ["xlsx", "xlsm", "xls", "ods", "csv", "tsv", "txt"];

/// How many cells hold something, across every sheet.
fn filled_cells(book: &Book) -> usize {
    book.sheets().iter().map(|sheet| sheet.cell_count()).sum()
}

/// How many cells hold a formula, across every sheet.
fn formula_cells(book: &Book) -> usize {
    book.sheets()
        .iter()
        .map(|sheet| sheet.all_cells().filter(|(_, cell)| cell.formula.is_some()).count())
        .sum()
}

/// What a format is called on screen, for the Info page and the browser.
fn format_name(format: FileFormat) -> &'static str {
    match format {
        FileFormat::Xlsx => "Excel workbook (.xlsx)",
        FileFormat::Xls => "Excel 97-2003 workbook (.xls)",
        FileFormat::Ods => "OpenDocument spreadsheet (.ods)",
        FileFormat::Csv => "Comma separated values (.csv)",
        FileFormat::Tsv => "Tab separated values (.tsv)",
    }
}

// ------------------------------------------------------------- the gallery

/// The size of a card's thumbnail: a sheet is wider than it is tall.
const THUMB_W: f64 = 172.0;
const THUMB_H: f64 = 104.0;

/// One card of the template gallery.
struct Preview {
    /// The template's id, or empty for the blank workbook.
    id: &'static str,
    title: &'static str,
    description: &'static str,
    cells: usize,
    thumbnail: Arc<Image>,
}

/// The gallery, built the first time it is shown and kept for the life of
/// the process: the templates are compiled in and never change.
static GALLERY: OnceLock<Vec<Preview>> = OnceLock::new();

fn gallery() -> &'static [Preview] {
    GALLERY.get_or_init(|| {
        let blank = ("", "Blank workbook", "One empty sheet, ready for anything");
        std::iter::once(blank)
            .chain(aos_core::templates::ALL.iter().copied())
            .filter_map(|(id, title, description)| {
                let book = if id.is_empty() { Book::new() } else { aos_core::templates::build(id)? };
                Some(Preview { id, title, description, cells: filled_cells(&book), thumbnail: thumbnail_of(&book) })
            })
            .collect()
    })
}

fn thumbnail_of(book: &Book) -> Arc<Image> {
    alterion_shell::preview::as_image(crate::preview::sheet_markup(book, THUMB_W, THUMB_H))
}

/// A recent workbook, read the way Open would read it.
struct RecentCard {
    name: String,
    path: PathBuf,
    sheets: usize,
    cells: usize,
    thumbnail: Arc<Image>,
}

/// A gallery card: a thumbnail over a caption. The same height whatever is
/// written in it, so cards with a description and cards without still line
/// up across rows.
fn card(
    id: impl Into<ElementId>,
    thumbnail: Arc<Image>,
    name: impl Into<SharedString>,
    lines: Vec<(SharedString, bool)>,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let c = *cx.colours();
    let id: ElementId = id.into();
    let group: SharedString = format!("tpl-{id}").into();
    div()
        .id(id)
        .group(group.clone())
        .w(px(236.0))
        .h(px(218.0))
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(c.surface)
        .border_1()
        .border_color(c.line)
        .rounded(px(5.0))
        .hover(move |s| s.border_color(c.accent_line).bg(c.surface_2))
        .active(move |s| s.bg(c.surface_3))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            div()
                .h(px(128.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .bg(c.surface_2)
                .border_b_1()
                .border_color(c.line)
                .group_hover(group.clone(), move |s| s.border_color(c.accent_line))
                .overflow_hidden()
                .child(img(thumbnail).w(px(THUMB_W as f32)).h(px(THUMB_H as f32))),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .px(px(11.0))
                .pt(px(9.0))
                .pb(px(11.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .group_hover(group, move |s| s.text_color(c.accent_bright))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name.into()),
                )
                .children(lines.into_iter().map(move |(text, is_count)| {
                    if is_count {
                        div().mt(px(6.0)).text_size(px(10.5)).text_color(c.accent).child(text)
                    } else {
                        div()
                            .mt(px(4.0))
                            .text_size(px(11.0))
                            .line_height(px(15.4))
                            .text_color(c.ink_soft)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(text)
                    }
                })),
        )
}

/// What clicking a template does. Unsaved work is asked about first: starting
/// a new workbook replaces what is on screen.
fn pick_template(state: &Entity<AppState>, id: &'static str, cx: &mut App) {
    state.edit(cx, |s| s.guard(PendingAction::NewFromTemplate(id.to_string())));
}

/// What a template's card says under its name.
fn template_count(cells: usize) -> String {
    match cells {
        0 => "Start from nothing".to_string(),
        count => format!("{count} cell{} filled in", plural(count)),
    }
}

// ----------------------------------------------------------- printing

/// Excel's Margins menu: its presets, kept in `aos_core::print::Margins`.
const MARGINS: [(&str, Margins); 3] = Margins::PRESETS;

/// The preset these margins are, if they are one.
fn margin_name(margins: &Margins) -> Option<&'static str> {
    margins.preset_name()
}

fn paper_label(paper: &Paper) -> &'static str {
    paper.name()
}

fn paper_named(label: &str) -> Paper {
    Paper::named(label).unwrap_or_default()
}

/// The scaling choices of the Print page, with the fit they set.
const SCALINGS: [(&str, Option<(u32, u32)>); 4] = [
    ("No Scaling", None),
    ("Fit Sheet on One Page", Some((1, 1))),
    ("Fit All Columns on One Page", Some((1, 0))),
    ("Fit All Rows on One Page", Some((0, 1))),
];

/// What a print covers, as Excel's first Print setting asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    ActiveSheet,
    Workbook,
    Selection,
}

impl Scope {
    const ORDER: [Scope; 3] = [Scope::ActiveSheet, Scope::Workbook, Scope::Selection];

    fn label(self) -> &'static str {
        match self {
            Scope::ActiveSheet => "Active sheet",
            Scope::Workbook => "Entire workbook",
            Scope::Selection => "Selection",
        }
    }
}

/// Where a print goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Destination {
    /// A printer queue, by the name the spooler takes.
    Queue(String),
    /// A file. Offered in the printer list, the way Excel offers its PDF
    /// printer, because it is the one destination that works on a machine
    /// with no printers at all.
    Pdf,
}

impl Destination {
    fn value(&self) -> String {
        match self {
            Destination::Queue(name) => format!("q:{name}"),
            Destination::Pdf => "pdf".to_string(),
        }
    }

    fn from_value(value: &str) -> Self {
        match value.strip_prefix("q:") {
            Some(name) => Destination::Queue(name.to_string()),
            None => Destination::Pdf,
        }
    }
}

/// The Print page's own settings, and the pages they make.
struct PrintState {
    setup: PrintSetup,
    scope: Scope,
    /// Asked for once per visit rather than on every render: it shells out to
    /// CUPS, and the list does not change while a page is being set up.
    /// `None` while the answer is on its way.
    queues: Option<Result<Vec<crate::spooler::Printer>, crate::spooler::NoPrinters>>,
    /// Where it goes, or `None` for the default: the system's default queue,
    /// or a PDF when there are no queues at all.
    chosen: Option<Destination>,
    copies: u16,
    /// The pages at the current settings, with the workbook generation they
    /// were cut at. Cleared by any change of setting.
    cuts: Option<(u64, Rc<Vec<PageCut>>)>,
    /// The page on show.
    current: usize,
    /// A PDF is being written for the printer or the file, so the button says
    /// so and a second press does not send a second copy.
    busy: bool,
}

// ------------------------------------------------------------- exporting

/// A format the Export page writes. Each one is a writer that exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Pdf,
    Csv,
    Tsv,
}

impl Format {
    const ALL: [Format; 3] = [Format::Pdf, Format::Csv, Format::Tsv];

    fn name(self) -> &'static str {
        match self {
            Format::Pdf => "PDF document",
            Format::Csv => "CSV (comma separated)",
            Format::Tsv => "Text (tab separated)",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Csv => "csv",
            Format::Tsv => "tsv",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Format::Pdf => "file-pdf",
            Format::Csv | Format::Tsv => "file-csv",
        }
    }

    /// The one line a card has room for.
    fn blurb(self) -> &'static str {
        match self {
            Format::Pdf => "The printed pages, to send or archive",
            Format::Csv => "The active sheet's values, for any program",
            Format::Tsv => "The same, separated by tabs",
        }
    }

    /// What the file holds, said plainly, so nobody finds out what was left
    /// behind after sending it.
    fn contents(self) -> &'static [&'static str] {
        match self {
            Format::Pdf => &[
                "The active sheet, paged the way the Print page shows it",
                "Text that can still be selected, searched and copied",
                "Fonts, colours and number formats as they are drawn",
            ],
            Format::Csv | Format::Tsv => &[
                "The active sheet only, one line per row",
                "Each cell as it is displayed; formulas are written as their results",
                "No formatting, column widths or other sheets",
            ],
        }
    }
}

// ----------------------------------------------------------- the view

/// The fields the pages type into. Made once and filled from the state each
/// time a page is entered.
struct Fields {
    search: Entity<TextInput>,
    user_name: Entity<TextInput>,
    initials: Entity<TextInput>,
    company: Entity<TextInput>,
    issuer: Entity<TextInput>,
    client_id: Entity<TextInput>,
    copies: Entity<TextInput>,
    pdf_target: Entity<TextInput>,
    /// Where the chosen export format is written. One field rather than one
    /// per format, so a folder typed for one is still there for the next.
    export_path: Entity<TextInput>,
}

/// The File menu, covering the whole window while it is open.
pub struct Backstage {
    shared: Shared,
    scroll: ScrollHandle,
    /// The page last drawn, so a change of page (or the menu being opened
    /// again) starts that page afresh.
    page: Option<BackstagePage>,
    options_page: Option<OptionsPage>,
    fields: Fields,
    browser: Entity<FileBrowser>,
    /// The recent workbooks with their thumbnails. `None` while they load.
    recent: Option<Rc<Vec<RecentCard>>>,
    print: PrintState,
    export_format: Format,
    /// A PDF export is being written, so its button says so.
    export_busy: bool,
    show_attributions: bool,
    /// Which action is waiting for a key press, and what the last binding
    /// displaced, so the user is told rather than left to discover it.
    recording: Option<Action>,
    displaced: Option<(Action, Action)>,
    /// Takes key presses before the keymap does while a shortcut is being
    /// recorded, which is exactly what lets a key that is already bound be
    /// captured instead of running.
    interceptor: Option<Subscription>,
    /// Whether the account card's Details are open.
    details_open: bool,
}

impl Backstage {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = shared.state.clone();

        // The menu closing means the next opening starts its page afresh.
        cx.observe(&state, |this, state, cx| {
            if state.read(cx).backstage.is_none() {
                this.page = None;
                this.options_page = None;
            }
        })
        .detach();

        let fields = Fields {
            search: field("Search for a template", window, cx, |_, _, _, _, cx| cx.notify()),
            user_name: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.user_name = text)
            }),
            initials: field("", window, cx, |this, text, _, _, cx| {
                this.shared.state.edit(cx, |s| s.user_initials = text)
            }),
            company: field("", window, cx, |this, text, _, _, cx| this.shared.state.edit(cx, |s| s.company = text)),
            issuer: field("https://auth.example.com", window, cx, |this, text, _, _, cx| {
                let value = text.trim().trim_end_matches('/').to_string();
                if this.shared.state.read(cx).idp_issuer != value {
                    this.shared.state.edit(cx, |s| s.idp_issuer = value);
                }
            }),
            client_id: field("alterion-open-sheets", window, cx, |this, text, _, _, cx| {
                let value = text.trim().to_string();
                if this.shared.state.read(cx).idp_client_id != value {
                    this.shared.state.edit(cx, |s| s.idp_client_id = value);
                }
            }),
            copies: field("1", window, cx, |this, text, typed, _, cx| {
                if typed == Typed::Settled {
                    let wanted = text.trim().parse::<u16>().unwrap_or(1);
                    this.set_copies(wanted, cx);
                }
            }),
            pdf_target: field("", window, cx, |_, _, _, _, _| {}),
            export_path: field("", window, cx, |_, _, _, _, _| {}),
        };

        let browser = cx.new(|cx| FileBrowser::new(shared, Browse::Open, window, cx));

        Self {
            shared: shared.clone(),
            scroll: ScrollHandle::new(),
            page: None,
            options_page: None,
            fields,
            browser,
            recent: None,
            print: PrintState {
                setup: PrintSetup::default(),
                scope: Scope::ActiveSheet,
                queues: None,
                chosen: None,
                copies: 1,
                cuts: None,
                current: 0,
                busy: false,
            },
            export_format: Format::Pdf,
            export_busy: false,
            show_attributions: false,
            recording: None,
            displaced: None,
            interceptor: None,
            details_open: false,
        }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// Start a page afresh.
    fn enter(&mut self, page: BackstagePage, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.show_attributions = false;
        self.stop_recording();
        match page {
            BackstagePage::Home => self.load_recent(cx),
            BackstagePage::New => fill(&self.fields.search.clone(), "", cx),
            BackstagePage::Open => self.browser.update(cx, |b, cx| b.reset(Browse::Open, cx)),
            BackstagePage::Save | BackstagePage::SaveAs => {
                self.browser.update(cx, |b, cx| b.reset(Browse::Save, cx))
            }
            BackstagePage::Print => self.enter_print(cx),
            BackstagePage::Export => self.enter_export(cx),
            BackstagePage::Account => self.refresh_if_due(cx),
            BackstagePage::Info | BackstagePage::About | BackstagePage::Options => {}
        }
    }

    /// Fill every field an Options page shows from the state.
    fn enter_options(&mut self, page: OptionsPage, cx: &mut Context<Self>) {
        self.stop_recording();
        self.displaced = None;
        let (name, initials, company, issuer, client) = {
            let s = self.state().read(cx);
            (
                s.user_name.clone(),
                s.user_initials.clone(),
                s.company.clone(),
                s.idp_issuer.clone(),
                s.idp_client_id.clone(),
            )
        };
        let f = &self.fields;
        let pairs = [
            (f.user_name.clone(), name),
            (f.initials.clone(), initials),
            (f.company.clone(), company),
            (f.issuer.clone(), issuer),
            (f.client_id.clone(), client),
        ];
        for (input, text) in pairs {
            fill(&input, text, cx);
        }
        if page == OptionsPage::Account {
            self.refresh_if_due(cx);
        }
    }

    /// Read the account back from the provider when a page showing it is
    /// opened. The window focus handler is the other trigger, and it is the
    /// one that cannot be relied on: a compositor is under no obligation to
    /// report focus the way an application expects. The staleness floor is
    /// shared with the focus path, so opening the page repeatedly does not
    /// turn into a stream of requests.
    fn refresh_if_due(&self, cx: &mut Context<Self>) {
        let due = {
            let read = self.state().read(cx);
            read.session.is_some()
                && read.account_checked_at.is_none_or(|at| at.elapsed() >= crate::state::ACCOUNT_RECHECK)
        };
        if due {
            let state = self.state().clone();
            cx.defer(move |cx| {
                state.edit(cx, |s| s.account_checked_at = Some(std::time::Instant::now()));
                crate::account::refresh_account(&state, cx);
            });
        }
    }

    /// Load the recent workbooks off the interface's thread. Files that no
    /// longer open are dropped rather than shown as broken cards: a workbook
    /// moved or deleted since it was last saved is not something to explain
    /// on the Home page, it is something not to offer.
    fn load_recent(&mut self, cx: &mut Context<Self>) {
        self.recent = None;
        let entries = self.state().read(cx).recent.clone();
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || {
                entries
                    .iter()
                    .take(6)
                    .filter_map(|entry| {
                        let book = aos_core::open(&entry.path).ok()?;
                        let markup = crate::preview::sheet_markup(&book, THUMB_W, THUMB_H);
                        Some((entry.name.clone(), entry.path.clone(), book.sheets().len(), filled_cells(&book), markup))
                    })
                    .collect::<Vec<_>>()
            },
            move |loaded, cx| {
                let cards = loaded
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, path, sheets, cells, markup)| RecentCard {
                        name,
                        path,
                        sheets,
                        cells,
                        thumbnail: alterion_shell::preview::as_image(markup),
                    })
                    .collect();
                let _ = this.update(cx, |this, cx| {
                    this.recent = Some(Rc::new(cards));
                    cx.notify();
                });
            },
        );
    }

    /// Where a workbook's own exports go by default: beside it, under its
    /// name, or in Documents under the untitled name.
    fn base_name(&self, cx: &App) -> PathBuf {
        self.state()
            .read(cx)
            .path
            .as_ref()
            .map(|p| p.with_extension(""))
            .unwrap_or_else(|| documents_dir().join(UNTITLED))
    }

    fn enter_print(&mut self, cx: &mut Context<Self>) {
        // Appended rather than set with `with_extension`, so a workbook named
        // "Budget 2.1" does not lose the ".1".
        let target = format!("{}.pdf", self.base_name(cx).display());
        // The Print page starts from the sheet's own page setup, as Excel's
        // does, and writes what is changed here back to the sheet.
        self.print.setup = {
            let s = self.state().read(cx);
            s.book.sheet(s.sheet).print.setup.clone()
        };
        self.print.scope = Scope::ActiveSheet;
        self.print.queues = None;
        self.print.chosen = None;
        self.print.copies = 1;
        self.print.cuts = None;
        self.print.current = 0;
        self.print.busy = false;
        fill(&self.fields.copies.clone(), "1", cx);
        fill(&self.fields.pdf_target.clone(), target, cx);
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(cx, crate::spooler::printers, move |found, cx| {
            let _ = this.update(cx, |this, cx| {
                this.print.queues = Some(found.unwrap_or(Err(crate::spooler::NoPrinters::NotRunning)));
                cx.notify();
            });
        });
    }

    fn enter_export(&mut self, cx: &mut Context<Self>) {
        self.export_format = Format::Pdf;
        self.export_busy = false;
        let target = format!("{}.{}", self.base_name(cx).display(), Format::Pdf.extension());
        fill(&self.fields.export_path.clone(), target, cx);
    }

    // ------------------------------------------------------------- nav

    fn nav(&self, page: BackstagePage, cx: &mut Context<Self>) -> Div {
        let c = *cx.colours();
        let shared = self.shared.clone();
        let item = |entry: BackstagePage, cx: &App| {
            let active = entry == page;
            let shared = shared.clone();
            let group: SharedString = format!("bs-{entry:?}").into();
            div()
                .id(SharedString::from(format!("bs-item-{entry:?}")))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(11.0))
                .px(px(18.0))
                .py(px(8.0))
                .border_l_2()
                .border_color(if active { c.accent } else { gpui::transparent_black() })
                .bg(if active { c.accent_dim } else { gpui::transparent_black() })
                .text_size(px(13.0))
                .text_color(if active { c.accent_bright } else { c.ink_soft })
                .when(!active, |d| d.hover(move |s| s.bg(c.hover).text_color(c.ink)))
                .on_click(move |_, window, cx| {
                    shared.state.edit(cx, |s| s.backstage_message = None);
                    if entry == BackstagePage::Save {
                        crate::workspace::run_action(&shared, Action::Save, window, cx);
                    } else {
                        shared.state.edit(cx, |s| s.backstage = Some(entry));
                    }
                })
                .child(
                    div().w(px(16.0)).flex_none().flex().justify_center().child(
                        crate::icons::icon(entry.glyph(), 16.0, cx)
                            .text_color(if active { c.accent } else { c.ink_faint })
                            .group_hover(group, move |s| s.text_color(c.accent)),
                    ),
                )
                .child(entry.label())
        };
        let rule = || div().h(px(1.0)).mx(px(14.0)).my(px(7.0)).bg(c.line);
        let back = self.state().clone();
        let close = self.state().clone();

        div()
            .w(px(196.0))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .pt(px(6.0))
            .pb(px(10.0))
            .bg(c.surface_2)
            .border_r_1()
            .border_color(c.line)
            .child(
                div()
                    .id("bs-back")
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(40.0))
                    .px(px(14.0))
                    .text_size(px(13.0))
                    .text_color(c.accent)
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, _, cx| {
                        back.edit(cx, |s| {
                            s.backstage = None;
                            s.backstage_message = None;
                        })
                    })
                    .child(crate::icons::icon("back", 18.0, cx).text_color(c.accent))
                    .child("Back"),
            )
            .children(
                [
                    BackstagePage::Home,
                    BackstagePage::Info,
                    BackstagePage::New,
                    BackstagePage::Open,
                    BackstagePage::Save,
                    BackstagePage::SaveAs,
                    BackstagePage::Print,
                    BackstagePage::Export,
                ]
                .into_iter()
                .map(|entry| item(entry, cx)),
            )
            // Everything above is about the workbook; what follows is about
            // the application, so it sits at the foot of the list.
            .child(div().flex_1().min_h(px(12.0)))
            .child(rule())
            .child(item(BackstagePage::Account, cx))
            .child(item(BackstagePage::About, cx))
            .child(item(BackstagePage::Options, cx))
            .child(rule())
            .child(
                div()
                    .id("bs-close")
                    .flex()
                    .items_center()
                    .gap(px(11.0))
                    .px(px(18.0))
                    .py(px(8.0))
                    .border_l_2()
                    .border_color(gpui::transparent_black())
                    .text_size(px(13.0))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    .on_click(move |_, _, cx| close.edit(cx, |s| s.guard(PendingAction::CloseWorkbook)))
                    .child(
                        div()
                            .w(px(16.0))
                            .flex()
                            .justify_center()
                            .child(crate::icons::icon("x", 16.0, cx).text_color(c.ink_faint)),
                    )
                    .child("Close"),
            )
    }

    // ------------------------------------------------------------- Info

    /// What the workbook is and what it holds: where it lives, how big it is,
    /// and its sheets, with the start of the first sheet beside the figures.
    fn info(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let s = self.state().read(cx);
        let book = &s.book;
        let path = s
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not saved yet".to_string());
        let format = s.path.as_deref().and_then(FileFormat::from_path);

        let figures = vec![
            ("Sheets", book.sheets().len().to_string()),
            ("Cells used", filled_cells(book).to_string()),
            ("Formulas", formula_cells(book).to_string()),
            ("Named ranges", book.names().len().to_string()),
        ];

        let on_disk = s.path.as_ref().and_then(|p| std::fs::metadata(p).ok());
        let size = on_disk.as_ref().map(|m| kilobytes(m.len())).unwrap_or_else(|| "-".to_string());
        let modified = on_disk
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(|time| chrono::DateTime::<chrono::Local>::from(time).format("%-d %B %Y, %H:%M").to_string())
            .unwrap_or_else(|| "-".to_string());
        let properties = vec![
            ("Format".to_string(), format.map(format_name).unwrap_or("Not saved yet").to_string()),
            ("Size".to_string(), size),
            ("Modified".to_string(), modified),
            ("Unsaved changes".to_string(), if s.dirty() { "Yes" } else { "No" }.to_string()),
            ("Dates count from".to_string(), if book.date1904() { "1904" } else { "1900" }.to_string()),
        ];
        // The first dozen sheets and where their data runs, which is what
        // somebody asking "what is in here" usually wants; a workbook with
        // more says how many more rather than growing the card off the page.
        let shown = 12;
        let mut sheets: Vec<(String, String)> = book
            .sheets()
            .iter()
            .take(shown)
            .map(|sheet| {
                let extent = sheet.used_range().map(|used| used.a1()).unwrap_or_else(|| "Empty".to_string());
                (sheet.name.clone(), extent)
            })
            .collect();
        if book.sheets().len() > shown {
            let more = book.sheets().len() - shown;
            sheets.push((format!("and {more} more"), String::new()));
        }
        // A delimited file holds one sheet's values. Worth a warning rather
        // than a row: saving back to it leaves behind everything else.
        let alert = matches!(format, Some(FileFormat::Csv | FileFormat::Tsv)).then(|| {
            "This workbook came from a text file, which holds one sheet's values and nothing else. Saving back to it leaves out formulas, formatting and any other sheets; Save As an .xlsx keeps them."
        });
        let thumbnail = alterion_shell::preview::as_image(crate::preview::sheet_markup(book, 220.0, 140.0));

        div()
            .child(
                div()
                    .mb(px(20.0))
                    .child(title(s.name(), cx).mb(px(0.0)))
                    .child(div().mt(px(5.0)).text_size(px(11.0)).text_color(c.ink_faint).child(path)),
            )
            .children(confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .children(alert.map(|message| info_alert(message, cx)))
            // What saving would lose of what the file had (WP11).
            .children(aos_core::io::dropped_features(book).into_iter().map(|message| info_alert(message, cx)))
            .child(stat_tiles(figures, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(14.0))
                    .max_w(px(940.0))
                    .child(
                        div()
                            .flex_none()
                            .p(px(10.0))
                            .bg(c.surface_2)
                            .border_1()
                            .border_color(c.line)
                            .rounded(px(8.0))
                            .child(img(thumbnail).w(px(220.0)).h(px(140.0))),
                    )
                    .child(info_card("Properties", properties, cx).flex_1().min_w(px(280.0)).max_w(px(360.0)))
                    .child(info_card("Sheets", sheets, cx).flex_1().min_w(px(280.0)).max_w(px(360.0))),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------- Home

    fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let to_new = self.state().clone();
        let to_open = self.state().clone();
        let section = |heading: &'static str, link: AnyElement, first: bool, cx: &App| {
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .w_full()
                .mt(px(if first { 18.0 } else { 26.0 }))
                .child(sub(heading, cx).mt(px(if first { 0.0 } else { 24.0 })))
                .child(link)
        };

        // Blank first, then a few starters, the way the Office home screen
        // leads.
        let templates = div().flex().flex_wrap().gap(px(16.0)).children(gallery().iter().take(4).map(|preview| {
            let id = preview.id;
            let state = self.state().clone();
            card(
                SharedString::from(format!("home-{}", if id.is_empty() { "blank" } else { id })),
                preview.thumbnail.clone(),
                preview.title,
                vec![(template_count(preview.cells).into(), true)],
                cx,
                move |_, cx| pick_template(&state, id, cx),
            )
        }));

        let recent: AnyElement = match &self.recent {
            Some(cards) if !cards.is_empty() => div()
                .flex()
                .flex_wrap()
                .gap(px(16.0))
                .children(cards.iter().enumerate().map(|(index, entry)| {
                    let target = entry.path.clone();
                    let state = self.state().clone();
                    let folder = entry.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                    card(
                        ("recent", index),
                        entry.thumbnail.clone(),
                        entry.name.clone(),
                        vec![
                            (folder.into(), false),
                            (
                                format!(
                                    "{} sheet{}, {} cell{}",
                                    entry.sheets,
                                    plural(entry.sheets),
                                    entry.cells,
                                    plural(entry.cells)
                                )
                                .into(),
                                true,
                            ),
                        ],
                        cx,
                        move |_, cx| state.edit(cx, |s| s.guard(PendingAction::Open(target.clone()))),
                    )
                }))
                .into_any_element(),
            // Nothing drawn while the workbooks load: a card that is about to
            // be replaced is only a flicker.
            None => div().into_any_element(),
            Some(_) => div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .p(px(22.0))
                .max_w(px(520.0))
                .border_1()
                .border_dashed()
                .border_color(c.line)
                .rounded(px(8.0))
                .text_size(px(12.0))
                .text_color(c.ink_soft)
                .child(crate::icons::icon("open", 26.0, cx).text_color(c.accent))
                .child(
                    div()
                        .child(
                            div()
                                .mb(px(3.0))
                                .text_size(px(13.0))
                                .text_color(c.ink)
                                .child("No recent workbooks"),
                        )
                        .child("Workbooks you open or save appear here with a preview."),
                )
                .into_any_element(),
        };

        div()
            .child(title("Home", cx).mb(px(6.0)))
            .child(section(
                "New",
                link_button("home-more", "More templates", cx, move |_, cx| {
                    to_new.edit(cx, |s| s.backstage = Some(BackstagePage::New))
                })
                .into_any_element(),
                true,
                cx,
            ))
            .child(templates)
            .child(section(
                "Recent",
                link_button("home-browse", "Browse", cx, move |_, cx| {
                    to_open.edit(cx, |s| s.backstage = Some(BackstagePage::Open))
                })
                .into_any_element(),
                false,
                cx,
            ))
            .child(recent)
            .into_any_element()
    }

    // ------------------------------------------------------------- New

    fn new_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let needle = self.fields.search.read(cx).text().to_lowercase();
        let cards = gallery()
            .iter()
            .filter(|preview| {
                needle.is_empty()
                    || preview.title.to_lowercase().contains(&needle)
                    || preview.description.to_lowercase().contains(&needle)
            })
            .map(|preview| {
                let id = preview.id;
                let state = self.state().clone();
                card(
                    SharedString::from(format!("new-{}", if id.is_empty() { "blank" } else { id })),
                    preview.thumbnail.clone(),
                    preview.title,
                    vec![(preview.description.into(), false), (template_count(preview.cells).into(), true)],
                    cx,
                    move |_, cx| pick_template(&state, id, cx),
                )
            })
            .collect::<Vec<_>>();
        let nothing = cards.is_empty();

        div()
            .child(title("New", cx))
            .child(div().max_w(px(430.0)).my(px(10.0)).child(self.fields.search.clone()))
            .when(nothing, |page| page.child(hint("No template matches that search.", cx)))
            .child(div().mt(px(10.0)).flex().flex_wrap().gap(px(16.0)).children(cards))
            .into_any_element()
    }

    // ------------------------------------------------------------- Print

    /// Carry the scope into the setup: the area to print, or every sheet.
    fn apply_scope(&mut self, cx: &App) {
        let s = self.state().read(cx);
        let selection = s.selection.current();
        let kept = s.book.sheet(s.sheet).print.setup.area;
        self.print.setup.all_sheets = self.print.scope == Scope::Workbook;
        self.print.setup.area = if self.print.scope == Scope::Selection { Some(selection) } else { kept };
    }

    /// The pages at the current settings, cut now if anything changed.
    fn cuts(&mut self, cx: &App) -> Rc<Vec<PageCut>> {
        let generation = self.state().read(cx).book.generation();
        if let Some((at, cuts)) = &self.print.cuts
            && *at == generation
        {
            return cuts.clone();
        }
        self.apply_scope(cx);
        let cuts = {
            let s = self.shared.state.read(cx);
            Rc::new(aos_core::print::paginate(&s.book, s.sheet, &self.print.setup))
        };
        self.print.cuts = Some((generation, cuts.clone()));
        cuts
    }

    /// Change a print setting, and cut the pages again.
    fn change_setup(&mut self, change: impl FnOnce(&mut PrintState), cx: &mut Context<Self>) {
        let before = self.print.setup.clone();
        change(&mut self.print);
        if self.print.setup != before {
            // Paper, orientation, margins and scaling belong to the sheet, so
            // a choice made here is still there next time and is saved.
            let mut kept = self.print.setup.clone();
            kept.all_sheets = false;
            self.state().clone().update(cx, |s, _| {
                let sheet = s.sheet;
                s.book.edit_meta(sheet, |m| {
                    kept.area = m.print.setup.area;
                    m.print.setup = kept;
                });
            });
        }
        self.print.cuts = None;
        self.print.current = 0;
        cx.notify();
    }

    fn set_copies(&mut self, wanted: u16, cx: &mut Context<Self>) {
        let copies = wanted.clamp(1, 999);
        self.print.copies = copies;
        fill(&self.fields.copies.clone(), copies.to_string(), cx);
        cx.notify();
    }

    /// Where the print goes: what was picked, else the system's default
    /// queue, else a PDF. `None` while the queues are still being asked for.
    fn destination(&self) -> Option<Destination> {
        if let Some(chosen) = &self.print.chosen {
            return Some(chosen.clone());
        }
        match self.print.queues.as_ref()? {
            Ok(queues) => Some(
                queues
                    .iter()
                    .find(|queue| queue.default)
                    .or(queues.first())
                    .map(|queue| Destination::Queue(queue.name.clone()))
                    .unwrap_or(Destination::Pdf),
            ),
            Err(_) => Some(Destination::Pdf),
        }
    }

    fn turn_page(&mut self, by: isize, total: usize, cx: &mut Context<Self>) {
        let last = total.saturating_sub(1) as isize;
        self.print.current = (self.print.current as isize + by).clamp(0, last) as usize;
        cx.notify();
    }

    /// Write the pages as a PDF and send them where they are going: a print
    /// queue, or a file. The PDF is made here, from the workbook as it is on
    /// screen; only the spooling, which can wait on CUPS, goes to a worker.
    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(destination) = self.destination() else { return };
        if self.print.busy {
            return;
        }
        self.apply_scope(cx);
        let (bytes, title) = {
            let s = self.shared.state.read(cx);
            (aos_core::print::export_pdf_named(&s.book, s.sheet, &self.print.setup, &s.name()), s.name())
        };
        let copies = self.print.copies;
        let target = PathBuf::from(self.fields.pdf_target.read(cx).text().trim().to_string());
        self.print.busy = true;
        cx.notify();

        let state = self.state().clone();
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || match destination {
                Destination::Queue(queue) => {
                    crate::spooler::spool(&queue, &title, &bytes, copies).map_err(|e| ("Could not print", e))
                }
                Destination::Pdf => crate::spooler::save(&target, &bytes)
                    .map(|written| format!("Saved {}", written.display()))
                    .map_err(|e| ("Could not save", e)),
            },
            move |outcome, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.print.busy = false;
                    cx.notify();
                });
                let outcome =
                    outcome.unwrap_or(Err(("Could not print", "The writer stopped unexpectedly.".to_string())));
                state.edit(cx, |s| match outcome {
                    Ok(said) => {
                        s.status = said.clone();
                        s.backstage_message = Some(said);
                    }
                    Err((title, body)) => {
                        s.backstage_message = None;
                        s.dialog = Some(Dialog::Message { title: title.into(), body });
                    }
                });
            },
        );
    }

    /// The Print page: the settings on the left, the pages on the right.
    fn print_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let cuts = self.cuts(cx);
        let total = cuts.len();
        self.print.current = self.print.current.min(total.saturating_sub(1));
        div()
            .size_full()
            .flex()
            .gap(px(28.0))
            .child(self.print_settings(total, cx))
            .child(self.print_preview(&cuts, cx))
            .into_any_element()
    }

    fn print_settings(&self, total: usize, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let this = cx.entity().downgrade();
        let destination = self.destination();
        let busy = self.print.busy;
        let to_pdf = destination == Some(Destination::Pdf);
        let label = match (busy, to_pdf) {
            (true, true) => "Saving...",
            (true, false) => "Printing...",
            (false, true) => "Save PDF",
            (false, false) => "Print",
        };
        let send = this.clone();
        let go = Button::new("print-go", label)
            .primary()
            .disabled(busy || destination.is_none() || total == 0)
            .on_click(move |_, _, cx| {
                let _ = send.update(cx, |this, cx| this.send(cx));
            });

        let printer: AnyElement = match &self.print.queues {
            None => read_only("Looking for printers...", cx).into_any_element(),
            Some(found) => {
                let mut choices: Vec<Choice> = match found {
                    Ok(queues) => queues
                        .iter()
                        .map(|queue| {
                            let label =
                                if queue.default { format!("{} (default)", queue.name) } else { queue.name.clone() };
                            Choice::new(Destination::Queue(queue.name.clone()).value(), label)
                        })
                        .collect(),
                    Err(_) => Vec::new(),
                };
                choices.push(Choice::new(Destination::Pdf.value(), "Save as PDF"));
                let value = destination.as_ref().map(Destination::value).unwrap_or_default();
                let pick = this.clone();
                div()
                    .child(Select::new("print-printer", value, choices).on_change(move |value, _, cx| {
                        let chosen = Destination::from_value(value);
                        let _ = pick.update(cx, |this, cx| {
                            this.print.chosen = Some(chosen);
                            cx.notify();
                        });
                    }))
                    .children(found.as_ref().err().map(|why| hint(why.message(), cx)))
                    .into_any_element()
            }
        };

        let setup = &self.print.setup;
        let scope = this.clone();
        let paper = this.clone();
        let turn = this.clone();
        let margins = this.clone();
        let scaling = this.clone();
        let margin_value = margin_name(&setup.margins).map(str::to_string).unwrap_or_else(|| "Custom".to_string());
        let mut margin_choices: Vec<Choice> = MARGINS
            .iter()
            .map(|(name, m)| Choice::new(*name, format!("{name} (left {:.2} in, top {:.2} in)", m.left, m.top)))
            .collect();
        if margin_name(&setup.margins).is_none() {
            margin_choices.push(Choice::new("Custom", "Custom (set in Page Setup)"));
        }
        let mut scaling_choices: Vec<Choice> = SCALINGS.iter().map(|(name, _)| Choice::plain(*name)).collect();
        if setup.scaling_name() == "Custom Scaling" {
            scaling_choices.push(Choice::plain("Custom Scaling"));
        }
        let check = |id: &'static str, label: &'static str, on: bool, flip: fn(&mut PrintSetup)| {
            let this = this.clone();
            opt_check(
                id,
                label,
                on,
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.change_setup(|print| flip(&mut print.setup), cx));
                },
                cx,
            )
        };

        div()
            .id("print-settings")
            .w(px(300.0))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .pr(px(8.0))
            .child(title("Print", cx).mb(px(14.0)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(go)
                    .when(!to_pdf, |row| {
                        row.child(div().text_color(c.ink_soft).text_size(px(12.0)).child("Copies"))
                            .child(div().w(px(64.0)).child(self.fields.copies.clone()))
                    }),
            )
            .children(confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .child(labelled("Printer", printer, cx))
            .when(to_pdf, |d| d.child(labelled("Save to", self.fields.pdf_target.clone(), cx)))
            .child(sep(cx))
            .child(labelled(
                "Print what",
                Select::new(
                    "print-scope",
                    self.print.scope.label(),
                    Scope::ORDER.iter().map(|scope| Choice::plain(scope.label())).collect(),
                )
                .on_change(move |value, _, cx| {
                    let picked = Scope::ORDER.into_iter().find(|s| s.label() == value).unwrap_or(Scope::ActiveSheet);
                    let _ = scope.update(cx, |this, cx| this.change_setup(|print| print.scope = picked, cx));
                }),
                cx,
            ))
            .child(labelled(
                "Paper",
                Select::new(
                    "print-paper",
                    paper_label(&setup.paper),
                    Paper::ALL.iter().map(|p| Choice::plain(p.name())).collect(),
                )
                .on_change(move |value, _, cx| {
                    let picked = value.to_string();
                    let _ = paper
                        .update(cx, |this, cx| this.change_setup(|print| print.setup.paper = paper_named(&picked), cx));
                }),
                cx,
            ))
            .child(labelled(
                "Orientation",
                Select::new(
                    "print-orientation",
                    if setup.landscape { "Landscape" } else { "Portrait" },
                    vec![Choice::plain("Portrait"), Choice::plain("Landscape")],
                )
                .on_change(move |value, _, cx| {
                    let landscape = value == "Landscape";
                    let _ = turn.update(cx, |this, cx| this.change_setup(|print| print.setup.landscape = landscape, cx));
                }),
                cx,
            ))
            .child(labelled(
                "Margins",
                Select::new("print-margins", margin_value, margin_choices).on_change(move |value, _, cx| {
                    if let Some((_, m)) = MARGINS.iter().find(|(name, _)| *name == value) {
                        let m = *m;
                        let _ = margins.update(cx, |this, cx| this.change_setup(|print| print.setup.margins = m, cx));
                    }
                }),
                cx,
            ))
            .child(labelled(
                "Scaling",
                Select::new("print-scaling", setup.scaling_name(), scaling_choices).on_change(move |value, _, cx| {
                    if let Some((_, fit)) = SCALINGS.iter().find(|(name, _)| *name == value) {
                        let fit = *fit;
                        let _ = scaling.update(cx, |this, cx| {
                            this.change_setup(
                                |print| {
                                    print.setup.fit = fit;
                                    print.setup.scale = 100;
                                },
                                cx,
                            )
                        });
                    }
                }),
                cx,
            ))
            .child(
                div()
                    .mt(px(14.0))
                    .child(check("print-gridlines", "Print gridlines", setup.gridlines, |s| s.gridlines = !s.gridlines))
                    .child(check("print-headings", "Print row and column headings", setup.headings, |s| {
                        s.headings = !s.headings
                    }))
                    .child(check("print-center", "Centre on page horizontally", setup.center_h, |s| {
                        s.center_h = !s.center_h
                    })),
            )
            .into_any_element()
    }

    fn print_preview(&self, cuts: &Rc<Vec<PageCut>>, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let total = cuts.len();
        let current = self.print.current;
        let setup = &self.print.setup;
        let width = if setup.landscape { 620.0 } else { 470.0 };
        let (page, sheet_name) = {
            let s = self.state().read(cx);
            match cuts.get(current) {
                Some(cut) => (
                    Some(crate::preview::page(&s.book, cut, setup, width, current as u32 + 1, total as u32)),
                    s.book.sheets().get(cut.sheet).map(|sheet| sheet.name.clone()),
                ),
                None => (None, None),
            }
        };
        let back = cx.entity().downgrade();
        let ahead = back.clone();
        let paper = page.unwrap_or_else(|| {
            div()
                .w(px(width))
                .h(px(crate::preview::page_height(setup, width)))
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::white())
                .text_color(gpui::black().opacity(0.5))
                .child("Nothing to print")
        });

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c.surface_2)
            .border_1()
            .border_color(c.line)
            .rounded(px(8.0))
            .child(
                div()
                    .id("print-stage")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(24.0))
                    .flex()
                    .justify_center()
                    .child(div().flex_none().border_1().border_color(c.line).child(paper)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(c.line)
                    .text_size(px(12.0))
                    .text_color(c.ink_soft)
                    .child(
                        Button::icon_only("print-prev", "caret-left")
                            .tooltip("Previous page")
                            .disabled(current == 0)
                            .on_click(move |_, _, cx| {
                                let _ = back.update(cx, |this, cx| this.turn_page(-1, total, cx));
                            }),
                    )
                    .child(format!("Page {} of {}", (current + 1).min(total), total))
                    .child(
                        Button::icon_only("print-next", "caret-right")
                            .tooltip("Next page")
                            .disabled(current + 1 >= total)
                            .on_click(move |_, _, cx| {
                                let _ = ahead.update(cx, |this, cx| this.turn_page(1, total, cx));
                            }),
                    )
                    .children(sheet_name.map(|name| div().text_color(c.ink_faint).child(name))),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------- Export

    /// Pick a format, and carry the file name across to it: whatever folder
    /// or name was typed for one format is still wanted for the next.
    fn choose_format(&mut self, format: Format, cx: &mut Context<Self>) {
        self.export_format = format;
        let input = self.fields.export_path.clone();
        let typed = PathBuf::from(input.read(cx).text().trim().to_string());
        let known: Vec<&str> = Format::ALL.iter().map(|f| f.extension()).collect();
        let target = ending_with(&typed, format.extension(), &known);
        fill(&input, target.display().to_string(), cx);
        cx.notify();
    }

    /// Write the workbook in the chosen format and say how it went: a line on
    /// the page when it worked, a dialog when it did not.
    fn export(&mut self, cx: &mut Context<Self>) {
        if self.export_busy {
            return;
        }
        let format = self.export_format;
        let typed = PathBuf::from(self.fields.export_path.read(cx).text().trim().to_string());
        let known: Vec<&str> = Format::ALL.iter().map(|f| f.extension()).collect();
        let path = ending_with(&typed, format.extension(), &known);
        let bytes = match format {
            Format::Csv | Format::Tsv => {
                self.state().edit(cx, |s| s.export_delimited(path, format == Format::Tsv));
                return;
            }
            Format::Pdf => {
                let s = self.state().read(cx);
                aos_core::print::export_pdf_named(&s.book, s.sheet, &s.book.sheet(s.sheet).print.setup, &s.name())
            }
        };
        self.export_busy = true;
        cx.notify();

        let state = self.state().clone();
        let this = cx.entity().downgrade();
        crate::cloud::off_thread(
            cx,
            move || crate::spooler::save(&path, &bytes).map(|written| (written, bytes.len())),
            move |outcome, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.export_busy = false;
                    cx.notify();
                });
                let outcome = outcome.unwrap_or_else(|| Err("The writer stopped unexpectedly.".to_string()));
                state.edit(cx, |s| match outcome {
                    Ok((written, size)) => {
                        s.status = format!("Exported {}", written.display());
                        s.backstage_message =
                            Some(format!("Saved {} ({})", written.display(), kilobytes(size as u64)));
                    }
                    Err(complaint) => {
                        s.backstage_message = None;
                        s.dialog = Some(Dialog::Message { title: "Could not export".into(), body: complaint });
                    }
                });
            },
        );
    }

    /// The Export page: the formats as cards, then what the chosen one holds,
    /// where it is written, and the button.
    fn export_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let picked = self.export_format;
        let sheet_name = {
            let s = self.state().read(cx);
            s.book.sheets().get(s.sheet).map(|sheet| sheet.name.clone()).unwrap_or_default()
        };
        let this = cx.entity().downgrade();
        let cards = Format::ALL.into_iter().map(|format| {
            let chosen = format == picked;
            let this = this.clone();
            div()
                .id(SharedString::from(format!("export-{format:?}")))
                .w(px(230.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .bg(if chosen { c.accent_dim } else { c.surface })
                .border_1()
                .border_color(if chosen { c.accent } else { c.line })
                .rounded(px(8.0))
                .when(!chosen, |d| d.hover(move |s| s.border_color(c.accent_line).bg(c.surface_2)))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_format(format, cx));
                })
                .child(crate::icons::icon(format.icon(), 24.0, cx).text_color(c.accent))
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if chosen { c.accent_bright } else { c.ink })
                                .child(format.name()),
                        )
                        .child(div().mt(px(2.0)).text_size(px(11.0)).text_color(c.ink_soft).child(format.blurb())),
                )
        });
        let go = this.clone();
        let label = if self.export_busy { "Exporting..." } else { "Export" };

        div()
            .child(title("Export", cx))
            .children(confirmation(self.state().read(cx).backstage_message.clone(), cx))
            .child(div().flex().flex_wrap().gap(px(12.0)).max_w(px(740.0)).children(cards))
            .child(sub(picked.name(), cx))
            .child(div().max_w(px(680.0)).children(picked.contents().iter().map(|line| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .py(px(3.0))
                    .text_size(px(12.0))
                    .text_color(c.ink)
                    .child(crate::icons::icon("check", 12.0, cx).mt(px(3.0)).text_color(c.accent))
                    .child(*line)
            })))
            .when(picked != Format::Pdf, |page| {
                page.child(hint(format!("The active sheet is {sheet_name}. Switch sheets first to export another one."), cx))
            })
            .child(field_row("Save to", cx).child(div().flex_1().min_w_0().child(self.fields.export_path.clone())))
            .child(field_row("", cx).child(Button::new("export-go", label).primary().disabled(self.export_busy).on_click(
                move |_, _, cx| {
                    let _ = go.update(cx, |this, cx| this.export(cx));
                },
            )))
            .child(hint(
                "Exporting writes a copy and leaves the workbook where it is. A file already at that name is replaced.",
                cx,
            ))
            .into_any_element()
    }

    // ------------------------------------------------------------- Account

    fn account_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let (sign_in, name, company, working, message) = {
            let s = self.state().read(cx);
            (s.sign_in, s.display_name(), s.company.clone(), s.working, s.cloud_message.clone())
        };
        let to_options = self.state().clone();
        let user = vec![
            ("Name".to_string(), if name.trim().is_empty() { "Not set".to_string() } else { name }),
            ("Company".to_string(), if company.trim().is_empty() { "Not set".to_string() } else { company }),
        ];

        let page = div()
            .child(title("Account", cx))
            .child(div().max_w(px(560.0)).mb(px(20.0)).child(info_card("This copy", user, cx)))
            .child(opt_head("Alterion account", true, cx));
        let page = if sign_in {
            page.child(div().max_w(px(740.0)).child(self.account_card(cx))).children(match (working, message) {
                (Some(working), _) => Some(opt_note(working.waiting(), cx)),
                (None, Some(message)) => Some(opt_note(message, cx)),
                _ => None,
            })
        } else {
            page.child(opt_note(
                "Signing in is off, so nothing about this copy leaves the machine. It can be turned on in Options.",
                cx,
            ))
        };
        page.child(link_button("account-options", "Account options", cx, move |_, cx| {
            to_options.edit(cx, |s| {
                s.options_page = OptionsPage::Account;
                s.backstage = Some(BackstagePage::Options);
            })
        }))
        .into_any_element()
    }
}

// ------------------------------------------------------------------ About

/// What this application actually uses, grouped by what each thing does
/// here. An attributions page that names the wrong libraries is worse than
/// none: it is a licence claim that is not true.
const ATTRIBUTIONS: [AttributionGroup; 4] = [
    (
        "Application",
        &[
            ("gpui", "Apache-2.0", "https://github.com/zed-industries/zed"),
            ("Parley", "Apache-2.0 / MIT", "https://github.com/linebender/parley"),
            ("unicode-segmentation", "MIT / Apache-2.0", "https://github.com/unicode-rs/unicode-segmentation"),
            ("ureq", "MIT / Apache-2.0", "https://github.com/algesten/ureq"),
            ("sha2", "MIT / Apache-2.0", "https://github.com/RustCrypto/hashes"),
            ("chrono", "MIT / Apache-2.0", "https://github.com/chronotope/chrono"),
            ("serde", "MIT / Apache-2.0", "https://github.com/serde-rs/serde"),
            ("serde_json", "MIT / Apache-2.0", "https://github.com/serde-rs/json"),
        ],
    ),
    (
        "Reading and writing workbooks",
        &[
            ("calamine", "MIT", "https://github.com/tafia/calamine"),
            ("rust_xlsxwriter", "MIT / Apache-2.0", "https://github.com/jmcnamara/rust_xlsxwriter"),
            ("quick-xml", "MIT", "https://github.com/tafia/quick-xml"),
            ("zip", "MIT", "https://github.com/zip-rs/zip2"),
            ("flate2", "MIT / Apache-2.0", "https://github.com/rust-lang/flate2-rs"),
            ("pdf-writer", "MIT / Apache-2.0", "https://github.com/typst/pdf-writer"),
        ],
    ),
    ("Fonts", &[("Inter", "OFL-1.1", "https://github.com/rsms/inter")]),
    ("Artwork", &[("Lucide", "ISC", "https://github.com/lucide-icons/lucide")]),
];

impl Backstage {
    fn about_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let support = self.state().clone();
        let updates = self.state().clone();
        alterion_shell::backstage::about_page(
            About {
                kind: "Excel workbooks",
                formats: vec![
                    ("File format".into(), format_name(FileFormat::Xlsx).to_string()),
                    ("Also opens".into(), "Excel 97-2003 (.xls), OpenDocument (.ods), CSV and TSV".into()),
                ],
                skipped: self.state().read(cx).skip_version.clone(),
                attributions: &ATTRIBUTIONS,
                show_attributions: self.show_attributions,
                on_attributions: Rc::new(move |show, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.show_attributions = show;
                        cx.notify();
                    });
                }),
                on_support: Box::new(move |cx| support.edit(cx, |s| s.show_support())),
                on_updates: Box::new(move |cx| {
                    crate::updates::ask_in_background(&updates, cx);
                    updates.edit(cx, |s| s.dialog = Some(Dialog::UpdateAvailable));
                }),
            },
            cx,
        )
    }
}

// ---------------------------------------------------------------- Options

/// A tick box on an Options page that flips one field of the state.
fn state_check(
    state: &Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut AppState),
    cx: &App,
) -> Stateful<Div> {
    let state = state.clone();
    opt_check(id, label, on, move |_, cx| state.edit(cx, flip), cx)
}

impl Backstage {
    fn options_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let page = self.state().read(cx).options_page;
        let nav = div()
            .w(px(200.0))
            .flex_none()
            .flex()
            .flex_col()
            .border_1()
            .border_color(c.line)
            .rounded(px(6.0))
            .overflow_hidden()
            .children(OptionsPage::ORDER.into_iter().map(|entry| {
                let active = entry == page;
                let state = self.state().clone();
                div()
                    .id(SharedString::from(format!("opt-{entry:?}")))
                    .px(px(14.0))
                    .py(px(9.0))
                    .border_l_2()
                    .border_color(if active { c.accent } else { gpui::transparent_black() })
                    .bg(if active { c.accent_dim } else { gpui::transparent_black() })
                    .text_size(px(12.5))
                    .text_color(if active { c.accent_bright } else { c.ink_soft })
                    .when(!active, |d| d.hover(move |s| s.bg(c.hover).text_color(c.ink)))
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.options_page = entry))
                    .child(entry.label())
            }));

        let body = match page {
            OptionsPage::General => self.opt_general(cx),
            OptionsPage::Display => self.opt_display(cx),
            OptionsPage::Advanced => self.opt_advanced(cx),
            OptionsPage::Account => self.opt_account(cx),
            OptionsPage::Keyboard => self.opt_keyboard(cx),
        };

        div()
            .child(title("Options", cx))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(26.0))
                    .max_w(px(940.0))
                    .child(nav)
                    .child(div().flex_1().min_w_0().child(body)),
            )
            .into_any_element()
    }

    fn opt_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (name, update_check, patch_notes, support_page, skipped, sign_in) = {
            let s = state.read(cx);
            (
                s.user_name.clone(),
                s.update_check,
                s.patch_notes,
                s.support_page,
                s.skip_version.clone(),
                s.sign_in,
            )
        };
        // The name on the account, while there is one, filtered the way
        // `display_name` filters it, so what is shown here is exactly what
        // the application calls this person.
        let from_server = state
            .read(cx)
            .account
            .as_ref()
            .map(|account| account.name.trim().to_string())
            .filter(|name| !name.is_empty());

        let mut page = div().child(opt_head("Personalize your copy of Alterion Open Sheets", true, cx));
        page = match &from_server {
            Some(server_name) => page
                .child(setting(
                    "User name",
                    "From your Alterion account. Changed on your account page.",
                    read_only(server_name.clone(), cx),
                    cx,
                ))
                // Not thrown away, and said so. Somebody who typed a name here
                // before signing in should be able to see that it is still
                // there rather than wonder what happened to it.
                .when(!name.trim().is_empty() && name.trim() != server_name, |page| {
                    page.child(opt_aside(
                        format!(
                            "The name you typed here, {name}, is kept on this machine and used again when you sign out."
                        ),
                        cx,
                    ))
                }),
            None => page
                .child(setting("User name", "Written as the author of workbooks you save", self.fields.user_name.clone(), cx))
                .when(sign_in, |page| {
                    page.child(opt_aside(
                        "Signing in shows your account name here instead. This one is kept either way.",
                        cx,
                    ))
                }),
        };

        let skip_state = state.clone();

        page.child(setting("Initials", "", div().max_w(px(110.0)).child(self.fields.initials.clone()), cx))
            .child(setting("Company", "", self.fields.company.clone(), cx))
            .child(opt_head("Updates", false, cx))
            .child(opt_note(
                "Nothing is downloaded or installed without being asked for. Turning the check off stops it happening at all, including at start up.",
                cx,
            ))
            .child(state_check(&state, "opt-update-check", "Check for a newer version", update_check, |s| {
                s.update_check = !s.update_check
            }, cx))
            .child(state_check(&state, "opt-patch-notes", "Show what changed after an update", patch_notes, |s| {
                s.patch_notes = !s.patch_notes
            }, cx))
            .child(state_check(
                &state,
                "opt-support-page",
                "Offer the support page after an update",
                support_page,
                |s| s.support_page = !s.support_page,
                cx,
            ))
            // Only while there is one. A skip that cannot be found again is
            // somebody quietly not being offered a fix.
            .when(!skipped.is_empty(), |page| {
                page.child(setting(
                    "Skipped version",
                    "Not offered again. Anything newer still is.",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_size(px(10.5)).text_color(cx.colours().ink_faint).child(format!("v{skipped}")))
                        .child(Button::new("opt-unskip", "Offer it again").on_click(move |_, _, cx| {
                            skip_state.edit(cx, |s| s.offer_the_skipped_version_again())
                        })),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn opt_display(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (theme, formula_bar, headings) = {
            let s = state.read(cx);
            (s.theme, s.show_formula_bar, s.show_headings)
        };
        let theme_state = state.clone();

        div()
            .child(opt_head("Appearance", true, cx))
            .child(setting(
                "Theme",
                "System follows the desktop and changes with it",
                Select::new(
                    "opt-theme",
                    theme.label(),
                    crate::theme::ThemeChoice::ORDER.iter().map(|choice| Choice::plain(choice.label())).collect(),
                )
                .on_change(move |value, _, cx| {
                    theme_state.edit(cx, |s| s.theme = crate::theme::ThemeChoice::from_label(value))
                }),
                cx,
            ))
            .child(opt_head("Show", false, cx))
            .child(state_check(&state, "opt-formula-bar", "Formula bar", formula_bar, |s| {
                s.show_formula_bar = !s.show_formula_bar
            }, cx))
            .child(state_check(&state, "opt-headings", "Row and column headings", headings, |s| {
                s.show_headings = !s.show_headings
            }, cx))
            .into_any_element()
    }

    fn opt_advanced(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let enter_moves = state.read(cx).enter_moves;
        let moves = state.clone();
        let reset = state.clone();
        div()
            .child(opt_head("Editing", true, cx))
            .child(setting(
                "After pressing Enter, move",
                "Shift+Enter goes the other way",
                Select::new(
                    "opt-enter-moves",
                    enter_moves.label(),
                    crate::settings::EnterMoves::ORDER.iter().map(|way| Choice::plain(way.label())).collect(),
                )
                .on_change(move |value, _, cx| {
                    let picked = crate::settings::EnterMoves::ORDER
                        .into_iter()
                        .find(|way| way.label() == value)
                        .unwrap_or_default();
                    moves.edit(cx, |s| s.enter_moves = picked)
                }),
                cx,
            ))
            .child(opt_head("Reset", false, cx))
            .child(Button::new("opt-reset-display", "Reset display and editing options").danger().on_click(
                move |_, _, cx| {
                    reset.edit(cx, |s| {
                        s.show_formula_bar = true;
                        s.show_headings = true;
                        s.enter_moves = crate::settings::EnterMoves::default();
                        s.note("Display and editing options reset");
                    })
                },
            ))
            .into_any_element()
    }

    // ------------------------------------------------------- Account

    /// The Alterion account: which identity provider, and who this copy is
    /// signed in as.
    ///
    /// Two addresses and no secret. Everything else about a provider comes
    /// from its own discovery document, so somebody running their own changes
    /// the address and nothing else follows. There are no defaults either:
    /// the identity provider is self hosted, and shipping one address as the
    /// out of the box answer would point every copy that never changed it at
    /// somebody else's server.
    fn opt_account(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state().clone();
        let (on, working, message) = {
            let s = state.read(cx);
            (s.sign_in, s.working, s.cloud_message.clone())
        };
        let toggle = state.clone();
        let page = div()
            .child(opt_head("Alterion account", true, cx))
            .child(opt_note(
                "Signing in is optional. Everything in this application works without it, and nothing leaves this machine until you do.",
                cx,
            ))
            .child(opt_check("opt-sign-in", "Offer signing in", on, move |_, cx| {
                toggle.edit(cx, |s| {
                    s.sign_in = !s.sign_in;
                    // Start up skips the token store when this is off, so
                    // turning it on part way through a session is the other
                    // moment a sign in from last time can be picked up.
                    if s.sign_in && s.account.is_none() {
                        s.restore_session();
                    }
                })
            }, cx));
        if !on {
            return page.into_any_element();
        }

        page.child(sep(cx))
            .child(setting(
                "Identity provider URL",
                "The address you sign in at. Everything else about it, including where the browser goes, is read from its own discovery document.",
                self.fields.issuer.clone(),
                cx,
            ))
            .child(setting(
                "Client ID",
                "How this copy identifies itself to the identity provider. It is not a password, and there is no client secret to fill in: this application signs in with PKCE.",
                self.fields.client_id.clone(),
                cx,
            ))
            .child(sep(cx))
            .child(opt_head("This machine", true, cx))
            .child(self.account_card(cx))
            .children(match (working, message) {
                (Some(working), _) => Some(opt_note(working.waiting(), cx)),
                (None, Some(message)) => Some(opt_note(message, cx)),
                _ => None,
            })
            .into_any_element()
    }

    /// Who this copy is signed in as.
    ///
    /// A card rather than a paragraph, because "who am I signed in as" is a
    /// thing people look at rather than read. Managing the account itself
    /// happens in the browser, at the provider: a desktop application that
    /// collects a password is a place credentials can be taken with nothing
    /// gained, so there is nothing to edit here, on purpose.
    fn account_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let state = self.state().clone();
        let (account, device, working, signed_in_at, manage, cannot_sign_in, issuer) = {
            let s = state.read(cx);
            (
                s.account.clone(),
                s.device.clone(),
                s.working,
                s.session_summary(),
                s.account_page_url(),
                s.sign_in_blocked(),
                s.idp_issuer.clone(),
            )
        };
        let shell = || {
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .px(px(16.0))
                .py(px(14.0))
                .mb(px(12.0))
                .bg(c.surface_2)
                .border_1()
                .border_color(c.line)
                .rounded(px(8.0))
        };
        let avatar = |nobody: bool| {
            div()
                .size(px(44.0))
                .flex_none()
                .rounded(px(999.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .bg(if nobody { c.surface_3 } else { c.accent_dim })
                .border_1()
                .border_color(if nobody { c.line } else { c.accent_line })
                .text_color(if nobody { c.ink_faint } else { c.accent_bright })
        };
        let who = |name: String, email: Option<String>| {
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.ink)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name),
                )
                .children(email.map(|email| {
                    div()
                        .mt(px(2.0))
                        .text_size(px(11.5))
                        .text_color(c.ink_soft)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(email)
                }))
        };

        let Some(account) = account else {
            let sign_in = state.clone();
            let button = match (working, cannot_sign_in) {
                // The wait is the whole reason this state is drawn: a browser
                // opens somewhere else and this window looks asleep. A button
                // that says nothing gets pressed twice, and the second press
                // is a second sign in.
                (Some(Working::SigningIn), _) => {
                    Button::new("sign-in", "Waiting for your browser...").primary().disabled(true)
                }
                (_, Some(_)) => Button::new("sign-in", "Sign in with your browser").primary().disabled(true),
                (_, None) => Button::new("sign-in", "Sign in with your browser")
                    .primary()
                    .on_click(move |_, _, cx| crate::account::sign_in(&sign_in, cx)),
            };
            let aside = match (working, cannot_sign_in) {
                (Some(Working::SigningIn), _) => {
                    "Your browser has opened. Finish signing in there and this window will carry on by itself."
                        .to_string()
                }
                (_, Some(why)) => why.to_string(),
                (_, None) => format!("This opens your browser at {issuer}. Come back here when it says you are done."),
            };
            return div()
                .child(
                    shell()
                        .child(avatar(true).child(crate::icons::icon("account", 22.0, cx).text_color(c.ink_faint)))
                        .child(who(
                            "Not signed in".into(),
                            Some("Nothing leaves this machine until somebody signs in.".into()),
                        ))
                        .child(div().flex_none().flex().items_center().gap(px(8.0)).child(button)),
                )
                .child(opt_aside(aside, cx).ml(px(0.0)).mt(px(0.0)))
                .into_any_element();
        };

        let initials = account.initials();
        let face: AnyElement = match &account.picture {
            // Fetched by the image loader; nothing here waits on it, and the
            // initials stand in when it cannot be had.
            Some(url) => {
                let fallback = initials.clone();
                img(url.clone())
                    .size_full()
                    .with_fallback(move || {
                        div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(fallback.clone()).into_any_element()
                    })
                    .into_any_element()
            }
            None => div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials)
                .into_any_element(),
        };

        let busy = working.is_some();
        let manage_offered = manage.is_some();
        let open = state.clone();
        let refresh = state.clone();
        let sign_out = state.clone();
        let this = cx.entity().downgrade();
        let expanded = self.details_open;

        div()
            .child(
                shell()
                    .child(avatar(false).child(face))
                    .child(who(account.name.clone(), (!account.email.is_empty()).then(|| account.email.clone())))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .children(manage.map(|url| {
                                Button::new("manage-account", "Manage account").primary().disabled(busy).on_click(
                                    move |_, _, cx| {
                                        // Remembered, so that coming back to
                                        // this window is taken as "they may
                                        // have changed something" and the
                                        // details are read again.
                                        match crate::cloud::oauth::open_in_browser(&url) {
                                            Ok(()) => open.edit(cx, |s| s.account_page_opened = true),
                                            Err(why) => open.edit(cx, |s| s.cloud_message = Some(why.to_string())),
                                        }
                                    },
                                )
                            }))
                            // A way to ask, rather than wait to be told.
                            .child(Button::new("account-refresh", "Refresh").disabled(busy).on_click(move |_, _, cx| {
                                // Stamped here so the automatic triggers do
                                // not immediately ask again on top of this.
                                refresh.edit(cx, |s| s.account_checked_at = Some(std::time::Instant::now()));
                                crate::account::refresh_account(&refresh, cx);
                            }))
                            .child(
                                Button::new("sign-out", "Sign out")
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| crate::account::sign_out(&sign_out, cx)),
                            ),
                    ),
            )
            .when(manage_offered, |d| {
                d.child(
                    opt_aside(
                        "Your name, address and picture are changed on your account page, in your browser. This application never asks for your password.",
                        cx,
                    )
                    .ml(px(0.0))
                    .mt(px(0.0)),
                )
            })
            // Collapsed, because these are answers to questions nobody asks
            // twice.
            .child(
                div()
                    .mb(px(14.0))
                    .child(
                        div()
                            .id("acct-details")
                            .py(px(3.0))
                            .text_size(px(11.5))
                            .text_color(c.ink_soft)
                            .hover(move |s| s.text_color(c.ink))
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.details_open = !this.details_open;
                                    cx.notify();
                                });
                            })
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(crate::icons::icon(if expanded { "caret-down" } else { "caret-right" }, 11.0, cx))
                            .child("Details"),
                    )
                    .when(expanded, |d| {
                        let line = |text: String| {
                            div()
                                .mt(px(6.0))
                                .ml(px(14.0))
                                .max_w(px(560.0))
                                .text_size(px(11.0))
                                .line_height(px(17.0))
                                .text_color(c.ink_faint)
                                .child(text)
                        };
                        d.children(signed_in_at.map(|(at, until)| {
                            line(format!(
                                "Signed in at {at}. This pass lasts until {until}, and is renewed by itself before then."
                            ))
                        }))
                        .children(device.map(|device| {
                            line(format!(
                                "Tied to this machine ({device}), so the stored sign in is no use on another one. Replace the hardware and you simply sign in again."
                            ))
                        }))
                        .child(line(format!("Where the sign in is kept: {}", crate::cloud::tokens::store().describe())))
                    }),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------- Keyboard

    /// Every command the keyboard can reach, bound or not.
    ///
    /// Listing the unbound ones is the point: a list of only what is already
    /// bound tells you what the keyboard does, not what it could do. The list
    /// is generated from the action table, so a command added later turns up
    /// here without anyone remembering to add it.
    fn opt_keyboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let keys = self.state().read(cx).keys.clone();
        let mono = cx.theme().mono.clone();
        let this = cx.entity().downgrade();
        let reset_all = self.state().clone();
        let reset_this = this.clone();

        let mut group_names: Vec<&'static str> = Vec::new();
        for action in Action::ALL.into_iter().filter(|a| a.available()) {
            if !group_names.contains(&action.group()) {
                group_names.push(action.group());
            }
        }
        let groups = group_names.into_iter().enumerate().map(|(position, group)| {
            let actions: Vec<Action> = Action::ALL.iter().copied().filter(|a| a.available() && a.group() == group).collect();
            let count = actions.len();
            div()
                .when(position > 0, |d| d.mt(px(26.0)))
                .child(opt_head(group, true, cx).mb(px(9.0)))
                .child(
                    div()
                        .border_1()
                        .border_color(c.line)
                        .rounded(px(6.0))
                        .overflow_hidden()
                        .children(actions.into_iter().enumerate().map(|(index, action)| {
                            let binding = keys.binding(action);
                            let listening = self.recording == Some(action);
                            let record = this.clone();
                            let clear = this.clone();
                            let reset = this.clone();
                            div()
                                .id(SharedString::from(format!("key-{action:?}")))
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .px(px(12.0))
                                .py(px(7.0))
                                .when(index + 1 < count, |r| r.border_b_1().border_color(c.line_soft))
                                .bg(if listening { c.accent_dim } else { gpui::transparent_black() })
                                .when(!listening, |r| r.hover(move |s| s.bg(c.hover)))
                                .child(div().flex_1().min_w_0().text_size(px(12.0)).text_color(c.ink).child(action.label()))
                                .when(keys.is_customised(action), |r| {
                                    r.child(
                                        div()
                                            .id(SharedString::from(format!("key-changed-{action:?}")))
                                            .flex_none()
                                            .px(px(7.0))
                                            .py(px(1.0))
                                            .border_1()
                                            .border_color(c.accent_line)
                                            .rounded(px(999.0))
                                            .text_size(px(9.5))
                                            .text_color(c.accent)
                                            .tooltip(crate::controls::Tooltip::text("Changed from the default"))
                                            .child("CHANGED"),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("key-bind-{action:?}")))
                                        .min_w(px(190.0))
                                        .px(px(9.0))
                                        .py(px(4.0))
                                        .border_1()
                                        .border_color(if listening { c.accent } else { c.line })
                                        .rounded(px(5.0))
                                        .bg(c.surface_3)
                                        .text_size(px(11.5))
                                        .hover(move |s| s.border_color(c.accent_line))
                                        .on_click(move |_, _, cx| {
                                            let _ = record.update(cx, |this, cx| this.start_recording(action, cx));
                                        })
                                        .child(if listening {
                                            div().text_color(c.accent_bright).child("Press keys, Escape to cancel")
                                        } else if let Some(binding) = binding {
                                            div().font_family(mono.clone()).text_size(px(11.0)).text_color(c.ink).child(binding)
                                        } else {
                                            div().italic().text_color(c.ink_faint).child("Not assigned")
                                        }),
                                )
                                .child(
                                    Button::icon_only(SharedString::from(format!("key-clear-{action:?}")), "x")
                                        .icon_size(13.0)
                                        .tooltip("Remove this shortcut")
                                        .on_click(move |_, _, cx| {
                                            let _ = clear.update(cx, |this, cx| {
                                                this.stop_recording();
                                                this.shared.state.edit(cx, |s| s.keys.clear(action));
                                            });
                                        }),
                                )
                                .child(
                                    Button::icon_only(SharedString::from(format!("key-reset-{action:?}")), "undo")
                                        .icon_size(13.0)
                                        .tooltip("Put the default back")
                                        .on_click(move |_, _, cx| {
                                            let _ = reset.update(cx, |this, cx| {
                                                this.stop_recording();
                                                this.shared.state.edit(cx, |s| s.keys.reset(action));
                                            });
                                        }),
                                )
                        })),
                )
        });

        div()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(16.0))
                    .child(opt_head("Keyboard shortcuts", true, cx).mb(px(0.0)).flex_1())
                    .child(Button::new("keys-reset-all", "Reset all").on_click(move |_, _, cx| {
                        reset_all.edit(cx, |s| s.keys.reset_all());
                        let _ = reset_this.update(cx, |this, cx| {
                            this.stop_recording();
                            this.displaced = None;
                            cx.notify();
                        });
                    })),
            )
            .child(
                hint(
                    "Click a shortcut and press the keys you want. A key press already in use is taken from whatever had it.",
                    cx,
                )
                .mt(px(6.0))
                .mb(px(16.0)),
            )
            .children(self.displaced.map(|(taken, from)| {
                opt_note(format!("{} took that key press from {}, which now has none.", taken.label(), from.label()), cx)
            }))
            .children(groups)
            .into_any_element()
    }

    /// Wait for the next key press and bind it to `action`.
    ///
    /// The press is taken before the keymap sees it, which is exactly what
    /// lets a key that is already in use be captured instead of running.
    fn start_recording(&mut self, action: Action, cx: &mut Context<Self>) {
        self.displaced = None;
        self.recording = Some(action);
        if self.interceptor.is_none() {
            let this = cx.entity().downgrade();
            self.interceptor = Some(cx.intercept_keystrokes(move |event, _window, cx| {
                let Some(view) = this.upgrade() else { return };
                let Some(action) = view.read(cx).recording else { return };
                let keystroke = &event.keystroke;
                if keystroke.key == "escape" {
                    view.update(cx, |this, cx| {
                        this.recording = None;
                        cx.notify();
                    });
                    cx.stop_propagation();
                    return;
                }
                // A modifier on its own is not a shortcut, and is left to
                // pass so the next key can arrive with it held.
                let Some(pressed) = alterion_shell::keymap::shortcut_for(keystroke) else { return };
                let state = view.read(cx).shared.state.clone();
                let taken = state.edit(cx, |s| s.keys.bind(action, &pressed));
                view.update(cx, |this, cx| {
                    this.displaced = taken.map(|from| (action, from));
                    this.recording = None;
                    cx.notify();
                });
                cx.stop_propagation();
            }));
        }
        cx.notify();
    }

    /// Stop listening for a shortcut. The interceptor stays registered and
    /// does nothing while nothing is recording; it is dropped when the page is
    /// left, never from inside its own callback.
    fn stop_recording(&mut self) {
        self.recording = None;
    }
}

// --------------------------------------------------------------- rendering

impl Render for Backstage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (page, options_page) = {
            let s = self.state().read(cx);
            (s.backstage.unwrap_or(BackstagePage::Home), s.options_page)
        };
        if self.page != Some(page) {
            self.page = Some(page);
            self.options_page = None;
            if page != BackstagePage::Options || self.recording.is_none() {
                self.interceptor = None;
            }
            self.enter(page, cx);
        }
        if page == BackstagePage::Options && self.options_page != Some(options_page) {
            self.options_page = Some(options_page);
            self.interceptor = None;
            self.enter_options(options_page, cx);
        }

        let c = *cx.colours();
        let nav = self.nav(page, cx);
        let body = match page {
            BackstagePage::Home => self.home(cx),
            BackstagePage::Info => self.info(cx),
            BackstagePage::New => self.new_page(cx),
            BackstagePage::Open | BackstagePage::Save | BackstagePage::SaveAs => {
                self.browser.clone().into_any_element()
            }
            BackstagePage::Print => self.print_page(cx),
            BackstagePage::Export => self.export_page(cx),
            BackstagePage::Account => self.account_page(cx),
            BackstagePage::About => self.about_page(cx),
            BackstagePage::Options => self.options_view(cx),
        };

        // The print page fills the window and scrolls its own columns, so the
        // preview can be as tall as there is room for; every other page is a
        // column that scrolls as a whole.
        let content = if page == BackstagePage::Print {
            div().size_full().pt(px(26.0)).px(px(40.0)).pb(px(40.0)).child(body).into_any_element()
        } else {
            div()
                .size_full()
                .relative()
                .child(
                    div()
                        .id("bs-body")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .pt(px(26.0))
                        .px(px(40.0))
                        .pb(px(40.0))
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .child(Scrollbar::vertical("bs-scrollbar", self.scroll.clone())),
                )
                .into_any_element()
        };

        // The File menu covers the whole window, title bar included, so its
        // navigation runs from the top edge to the bottom. The strip above
        // the page keeps what the title bar did: drag to move, double click
        // to maximise, and the window buttons.
        let strip = div()
            .h(px(metrics::TITLE_BAR_H))
            .flex_none()
            .flex()
            .items_center()
            .child(crate::chrome::drag_region(div()))
            .when(!crate::chrome::platform_draws_buttons(), |strip| {
                strip.child(crate::chrome::window_buttons(crate::workspace::ask_to_quit(self.state()), window, cx))
            });
        let nav = div()
            .h_full()
            .flex_none()
            // Room for the traffic lights, which macOS draws over this corner.
            .when(crate::chrome::platform_draws_buttons(), |nav| nav.pt(px(metrics::TITLE_BAR_H)))
            .child(nav);
        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(strip)
            .child(div().flex_1().min_h_0().child(content));

        div()
            .id("backstage")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .bg(c.bg)
            .text_color(c.ink)
            .occlude()
            // Nothing behind the File menu answers a right click.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(nav)
            .child(content)
    }
}

// ------------------------------------------------------------- the browser

/// What a file browser is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browse {
    /// The Open page: a file is opened through the unsaved work guard.
    Open,
    /// The Save As page: a file sets the name, and Save writes.
    Save,
}

/// The formats Save As offers, in the order the menu lists them.
const SAVE_FORMATS: [FileFormat; 4] = [FileFormat::Xlsx, FileFormat::Ods, FileFormat::Csv, FileFormat::Tsv];

/// Where Save As writes `name` in `dir` as `format`. A name that already ends
/// in a format this application writes is taken at its word; otherwise the
/// chosen format's ending goes on.
fn save_target(dir: &Path, name: &str, format: FileFormat) -> PathBuf {
    let typed = dir.join(name);
    if FileFormat::from_path(&typed).is_some_and(FileFormat::can_write) {
        return typed;
    }
    ending_with(&typed, format.extension(), &WORKBOOK_ENDINGS)
}

/// A minimal file browser so Open and Save As work without a native dialog.
pub struct FileBrowser {
    shared: Shared,
    mode: Browse,
    dir: PathBuf,
    folder: Entity<TextInput>,
    filename: Entity<TextInput>,
    /// The format Save As writes when the name does not say.
    format: FileFormat,
    /// The folder's contents, read when the folder changes rather than on
    /// every frame.
    listing: Option<(PathBuf, Listing)>,
}

/// A folder's entries: the name shown, the path, and whether it is a folder.
type Listing = Rc<Vec<(String, PathBuf, bool)>>;

/// The height of one row of the listing.
const BROWSER_ROW: f32 = 36.0;

impl FileBrowser {
    pub fn new(shared: &Shared, mode: Browse, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = field("", window, cx, |this: &mut Self, text, typed, _, cx| {
            if typed == Typed::Settled {
                let candidate = PathBuf::from(text);
                if candidate.is_dir() && candidate != this.dir {
                    this.go(candidate, cx);
                }
            }
        });
        // Enter saves, through the subscription below; the focus merely
        // leaving the box does not, so nothing is done here.
        let filename = field("", window, cx, |_: &mut Self, _, _, _, _| {});
        let mut this = Self {
            shared: shared.clone(),
            mode,
            dir: documents_dir(),
            folder,
            filename,
            format: FileFormat::Xlsx,
            listing: None,
        };
        cx.subscribe(&this.filename, |this, _, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Submit {
                this.save(cx);
            }
        })
        .detach();
        this.reset(mode, cx);
        this
    }

    /// Start again from where the workbook lives, in the format it is in when
    /// that is one this application writes.
    pub fn reset(&mut self, mode: Browse, cx: &mut Context<Self>) {
        self.mode = mode;
        let (dir, name, format) = {
            let s = self.shared.state.read(cx);
            (
                s.path.as_ref().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(documents_dir),
                s.name(),
                s.path.as_deref().and_then(FileFormat::from_path).filter(|f| f.can_write()).unwrap_or(FileFormat::Xlsx),
            )
        };
        self.format = format;
        fill(&self.filename.clone(), name, cx);
        self.go(dir, cx);
    }

    fn go(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        fill(&self.folder.clone(), dir.display().to_string(), cx);
        self.dir = dir;
        self.listing = None;
        cx.notify();
    }

    /// Folders first, then the files this browser offers, both by name.
    fn listing(&mut self) -> Listing {
        if let Some((dir, list)) = &self.listing
            && *dir == self.dir
        {
            return list.clone();
        }
        let saving = self.mode == Browse::Save;
        let mut folders = Vec::new();
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    folders.push((name, path, true));
                } else if crate::state::offered_in_browser(&path, saving) {
                    files.push((name, path, false));
                }
            }
        }
        folders.sort_by_key(|a| a.0.to_lowercase());
        files.sort_by_key(|a| a.0.to_lowercase());
        folders.extend(files);
        let list = Rc::new(folders);
        self.listing = Some((self.dir.clone(), list.clone()));
        list
    }

    /// Change the format Save As writes, and the name's ending with it.
    fn choose_format(&mut self, format: FileFormat, cx: &mut Context<Self>) {
        self.format = format;
        let name = self.filename.read(cx).text().trim().to_string();
        let renamed = ending_with(Path::new(&name), format.extension(), &WORKBOOK_ENDINGS);
        // The stem alone when the ending only repeats the menu, which is how
        // the box was filled to begin with.
        let shown = renamed.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(name);
        fill(&self.filename.clone(), shown, cx);
        cx.notify();
    }

    /// Write the workbook to the folder under the typed name.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.mode != Browse::Save {
            return;
        }
        let name = self.filename.read(cx).text().trim().to_string();
        let name = if name.is_empty() { UNTITLED.to_string() } else { name };
        let target = save_target(&self.dir, &name, self.format);
        // Ask before writing over somebody's file: `save_workbook` writes
        // without looking, and an overwritten workbook is the kind of loss
        // nobody notices until they need the file.
        if target.exists() {
            let beside = crate::state::free_name_beside(&target).unwrap_or_else(|| target.clone());
            self.shared.state.edit(cx, |s| s.dialog = Some(Dialog::ConfirmOverwrite { path: target, beside }));
            return;
        }
        self.shared.state.edit(cx, |s| s.save_workbook(target));
    }
}

/// Workbooks and delimited text each get their own glyph, so it is obvious
/// what a row will open as.
fn glyph_for(path: &Path) -> &'static str {
    match FileFormat::from_path(path) {
        Some(FileFormat::Xlsx | FileFormat::Xls | FileFormat::Ods) => "file-spreadsheet",
        Some(FileFormat::Csv | FileFormat::Tsv) => "file-csv",
        None => "new",
    }
}

impl Render for FileBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let saving = self.mode == Browse::Save;
        let recent = self.shared.state.read(cx).recent.clone();
        let list = self.listing();
        let this = cx.entity().downgrade();

        let row = move |d: Stateful<Div>| {
            d.flex()
                .items_center()
                .gap(px(12.0))
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(4.0))
                .w_full()
                .text_color(c.ink)
                .hover(move |s| s.bg(c.hover))
        };

        let recent_list = (!saving && !recent.is_empty()).then(|| {
            div()
                .child(sub("Recent", cx))
                // The last five, and no more. A recent list is for getting back
                // to what somebody was just doing; Browse below is the way to
                // read a longer one.
                .child(div().max_w(px(680.0)).children(recent.iter().take(5).enumerate().map(|(index, entry)| {
                    let path = entry.path.clone();
                    let state = self.shared.state.clone();
                    row(div().id(("recent-row", index)))
                        .on_click(move |_, _, cx| state.edit(cx, |s| s.guard(PendingAction::Open(path.clone()))))
                        .child(crate::icons::icon(glyph_for(&entry.path), 22.0, cx).text_color(c.accent))
                        .child(
                            div()
                                .min_w_0()
                                .child(div().text_size(px(13.0)).child(entry.name.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(c.ink_faint)
                                        .child(entry.path.display().to_string()),
                                ),
                        )
                })))
        });

        let up = this.clone();
        let home = this.clone();
        let roots = crate::state::browser_roots();
        let mut folder_row = field_row("Folder", cx)
            .child(div().flex_1().min_w_0().child(self.folder.clone()))
            .child(Button::new("browse-up", "Up").on_click(move |_, _, cx| {
                let _ = up.update(cx, |this, cx| {
                    if let Some(parent) = this.dir.parent().map(PathBuf::from) {
                        this.go(parent, cx);
                    }
                });
            }))
            // Home, because the folder box can be typed into and walked out
            // of, and there should always be one press back to somewhere with
            // workbooks in it.
            .child(Button::new("browse-home", "Home").on_click(move |_, _, cx| {
                let _ = home.update(cx, |this, cx| this.go(documents_dir(), cx));
            }));
        // Empty on any platform with a single root. On Windows the parent of
        // `C:\` is nothing, so without these a workbook on another drive
        // cannot be navigated to at all.
        for (index, (label, root)) in roots.into_iter().enumerate() {
            let to = this.clone();
            folder_row = folder_row.child(Button::new(("browse-root", index), label).on_click(move |_, _, cx| {
                let _ = to.update(cx, |this, cx| this.go(root.clone(), cx));
            }));
        }

        let save_row = saving.then(|| {
            let save = this.clone();
            let kind = this.clone();
            div()
                .child(field_row("File name", cx).child(div().flex_1().min_w_0().child(self.filename.clone())))
                .child(
                    field_row("Save as type", cx).child(
                        div().flex_1().min_w_0().child(
                            Select::new(
                                "browse-format",
                                self.format.extension(),
                                SAVE_FORMATS
                                    .iter()
                                    .map(|format| Choice::new(format.extension(), format_name(*format)))
                                    .collect(),
                            )
                            .on_change(move |value, _, cx| {
                                let picked = SAVE_FORMATS
                                    .into_iter()
                                    .find(|format| format.extension() == value)
                                    .unwrap_or(FileFormat::Xlsx);
                                let _ = kind.update(cx, |this, cx| this.choose_format(picked, cx));
                            }),
                        ),
                    ),
                )
                .child(field_row("", cx).child(Button::new("browse-save", "Save").primary().on_click(
                    move |_, _, cx| {
                        let _ = save.update(cx, |this, cx| this.save(cx));
                    },
                )))
        });

        let count = list.len();
        let height = (count as f32 * BROWSER_ROW).min(320.0);
        let shown = list.clone();
        let mode = self.mode;
        let state = self.shared.state.clone();
        let files = uniform_list("browse-list", count, move |range, _, cx| {
            range
                .map(|index| {
                    let (name, path, is_dir) = shown[index].clone();
                    let target = path.clone();
                    let this = this.clone();
                    let state = state.clone();
                    let glyph = if is_dir { "folder" } else { glyph_for(&path) };
                    row(div().id(("browse-row", index)))
                        .h(px(BROWSER_ROW))
                        .on_click(move |_, _, cx| {
                            if is_dir {
                                let _ = this.update(cx, |this, cx| this.go(target.clone(), cx));
                                return;
                            }
                            match mode {
                                Browse::Save => {
                                    let stem = target
                                        .file_stem()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let picked = FileFormat::from_path(&target).filter(|f| f.can_write());
                                    let _ = this.update(cx, |this, cx| {
                                        if let Some(format) = picked {
                                            this.format = format;
                                        }
                                        fill(&this.filename.clone(), stem, cx);
                                        cx.notify();
                                    });
                                }
                                Browse::Open => state.edit(cx, |s| s.guard(PendingAction::Open(target.clone()))),
                            }
                        })
                        .child(crate::icons::icon(glyph, 20.0, cx).text_color(c.accent))
                        .child(div().text_size(px(13.0)).child(name))
                })
                .collect()
        })
        .h(px(height))
        .max_w(px(680.0));

        div()
            .child(title(if saving { "Save As" } else { "Open" }, cx))
            .children(confirmation(self.shared.state.read(cx).backstage_message.clone(), cx))
            .children(recent_list)
            .child(sub("Browse", cx))
            .child(folder_row)
            .children(save_row)
            .child(div().mt(px(10.0)).child(files))
            .child(hint(
                if saving {
                    "An Excel workbook (.xlsx) keeps every sheet, formula and format, and opens in Excel and everything that reads it. OpenDocument (.ods) is LibreOffice's own. CSV and TSV hold the values of the active sheet and nothing else."
                } else {
                    "Opens Excel workbooks (.xlsx, and the older .xls), OpenDocument spreadsheets (.ods), and comma or tab separated text (.csv, .tsv)."
                },
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_ending_keeps_the_dots_in_a_name() {
        let known = ["pdf", "csv", "tsv"];
        assert_eq!(ending_with(Path::new("Budget 2.1"), "pdf", &known), PathBuf::from("Budget 2.1.pdf"));
        assert_eq!(ending_with(Path::new("Budget.csv"), "pdf", &known), PathBuf::from("Budget.pdf"));
        assert_eq!(ending_with(Path::new("Budget.PDF"), "pdf", &known), PathBuf::from("Budget.PDF"));
    }

    #[test]
    fn save_as_takes_a_typed_ending_at_its_word() {
        let dir = Path::new("/books");
        assert_eq!(save_target(dir, "Sales", FileFormat::Xlsx), dir.join("Sales.xlsx"));
        assert_eq!(save_target(dir, "Sales.ods", FileFormat::Xlsx), dir.join("Sales.ods"));
        assert_eq!(save_target(dir, "Sales.csv", FileFormat::Tsv), dir.join("Sales.csv"));
        // An ending nothing here writes is swapped for the chosen one, the
        // way Excel saves an old .xls as an .xlsx.
        assert_eq!(save_target(dir, "Sales.xls", FileFormat::Xlsx), dir.join("Sales.xlsx"));
        assert_eq!(save_target(dir, "Q1 2.5", FileFormat::Xlsx), dir.join("Q1 2.5.xlsx"));
    }

    #[test]
    fn every_offered_format_is_one_that_writes() {
        assert!(SAVE_FORMATS.iter().all(|format| format.can_write()));
        let mut endings: Vec<&str> = Format::ALL.iter().map(|f| f.extension()).collect();
        endings.sort_unstable();
        endings.dedup();
        assert_eq!(endings.len(), Format::ALL.len(), "every export format has its own ending");
    }

    #[test]
    fn a_row_shows_what_it_will_open_as() {
        assert_eq!(glyph_for(Path::new("a.xlsx")), "file-spreadsheet");
        assert_eq!(glyph_for(Path::new("a.ods")), "file-spreadsheet");
        assert_eq!(glyph_for(Path::new("a.csv")), "file-csv");
        assert_eq!(glyph_for(Path::new("a.txt.bak")), "new");
    }

    #[test]
    fn margins_and_papers_are_named_both_ways() {
        assert_eq!(margin_name(&Margins::NORMAL), Some("Normal"));
        assert_eq!(margin_name(&Margins { left: 0.3, ..Margins::NORMAL }), None);
        for paper in Paper::ALL {
            assert_eq!(paper_named(paper_label(&paper)), paper);
        }
    }

    #[test]
    fn a_destination_survives_the_menu() {
        for destination in [Destination::Pdf, Destination::Queue("Office laser".into())] {
            assert_eq!(Destination::from_value(&destination.value()), destination);
        }
    }

    #[test]
    fn sizes_and_counts_read_as_people_say_them() {
        assert_eq!(kilobytes(512), "512 bytes");
        assert_eq!(kilobytes(2048), "2 KB");
        assert_eq!(kilobytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(template_count(0), "Start from nothing");
        assert_eq!(template_count(1), "1 cell filled in");
        assert_eq!(template_count(12), "12 cells filled in");
    }

    #[test]
    fn the_gallery_leads_with_a_blank_workbook() {
        let first = gallery().first().expect("a gallery");
        assert_eq!(first.id, "");
        assert_eq!(first.cells, 0);
        assert_eq!(gallery().len(), aos_core::templates::ALL.len() + 1, "every template builds");
    }
}
