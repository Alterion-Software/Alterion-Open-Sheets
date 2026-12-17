//! Title bar, Quick Access Toolbar, tab strip and the ribbon itself.
//!
//! Group and command names follow Excel, so the muscle memory carries over.
//! Every button on it does something: a command that is not built yet is not
//! drawn, rather than drawn and dead, so reading the ribbon is an honest
//! account of what the application can do. Every button drawn with a caret
//! opens a real menu.
//!
//! The frame around the tabs (the title bar's layout, the tab strip, pinning
//! and peeking, and the buttons every group is built from) is the shell's,
//! in `alterion_shell::ribbon`. What is here is Open Sheets' own: the tabs
//! and what their commands do.

use std::rc::Rc;

use aos_core::{HAlign, VAlign};
use alterion_shell::ribbon::{
    ComboBox, Fit, Kit as Pieces, LARGE, RibbonFrame, RibbonHost, RibbonView, SMALL, col, qat_button, row,
};
use gpui::{AnyElement, App, Context, Entity, IntoElement, MouseButton, SharedString, Window, div, prelude::*, px};

use crate::controls::{MenuOption, Tooltip};
use crate::fontlist::FontBox;
use crate::keymap::Action;
use crate::state::{AppState, BackstagePage, BorderPreset, Dialog, Edit, RibbonTab, ZOOM_STEPS};
use crate::theme::{ActiveTheme, ThemeChoice};
use crate::workspace::{Shared, run_action};

/// The buttons a group is built from, for this ribbon.
pub type Kit = Pieces<Ribbon>;

/// The places on the ribbon where a work package's commands go: Excel's
/// groups, tab by tab. A group that exists already (Sort & Filter, Defined
/// Names) gets the package's controls after its own; a group that does not
/// (Styles, Charts, the whole Page Layout and Review tabs) is drawn only
/// once some package puts something in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    HomeClipboard,
    HomeStyles,
    HomeEditing,
    InsertTables,
    InsertCharts,
    InsertLinks,
    InsertComments,
    InsertText,
    PageSetup,
    PageScale,
    PageSheetOptions,
    FormulasNames,
    FormulasAuditing,
    DataSortFilter,
    DataTools,
    ReviewProofing,
    ReviewComments,
    ReviewNotes,
    ReviewProtect,
    ViewWorkbook,
}

/// A work package's ribbon: the controls it puts in a slot, usually none.
type RibbonHook = fn(Slot, &Kit, &App) -> Vec<AnyElement>;

/// Every work package's ribbon, in the order their controls are laid out
/// when two share a slot.
const RIBBON_HOOKS: [RibbonHook; 10] = [
    crate::clipboard::ribbon,  // WP12
    crate::rules::ribbon,      // WP1
    crate::tables::ribbon,     // WP6
    crate::filter::ribbon,     // WP2
    crate::pivotpane::ribbon,  // WP4
    crate::chart::ribbon,      // WP3
    crate::notes::ribbon,      // WP7
    crate::pagelayout::ribbon, // WP8
    crate::review::ribbon,     // WP9
    crate::audit::ribbon,      // WP10
];

/// The controls every work package puts in a slot.
fn slot(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    RIBBON_HOOKS.iter().flat_map(|hook| hook(slot, k, cx)).collect()
}

/// A group of its own for a slot, when anything is in it.
fn slot_group(title: &'static str, which: Slot, k: &Kit, cx: &App) -> Option<AnyElement> {
    let controls = slot(which, k, cx);
    (!controls.is_empty()).then(|| k.group(title, controls))
}

/// A command that is one change to the state, the shape most of the ribbon
/// is.
fn act(f: impl Fn(&mut AppState) + 'static) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| f(s))
}

/// A command the keyboard has too, run exactly as the keyboard runs it.
fn key(action: Action) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared: &Shared, window: &mut Window, cx: &mut App| run_action(shared, action, window, cx)
}

/// The font sizes the Font Size box offers, as Excel's does.
pub const FONT_SIZES: [&str; 16] =
    ["8", "9", "10", "11", "12", "14", "16", "18", "20", "22", "24", "26", "28", "36", "48", "72"];

pub fn size_options() -> Vec<String> {
    FONT_SIZES.iter().map(|size| size.to_string()).collect()
}

/// The Number Format box's list: Excel's names, and the codes they stand for.
pub use aos_core::numfmt::PRESETS as NUMBER_FORMATS;

/// The colours the Fill and Font Color pickers offer: Excel's standard row,
/// then a few tints. Stored in the workbook as they are, so they are data
/// rather than a palette and the same in either theme.
const SWATCHES: [(u32, &str); 20] = [
    (0xC00000, "Dark Red"),
    (0xFF0000, "Red"),
    (0xFFC000, "Orange"),
    (0xFFFF00, "Yellow"),
    (0x92D050, "Light Green"),
    (0x00B050, "Green"),
    (0x00B0F0, "Light Blue"),
    (0x0070C0, "Blue"),
    (0x002060, "Dark Blue"),
    (0x7030A0, "Purple"),
    (0x000000, "Black"),
    (0x595959, "Dark Grey"),
    (0xA6A6A6, "Grey"),
    (0xD9D9D9, "Light Grey"),
    (0xFFFFFF, "White"),
    (0xFCE4D6, "Peach"),
    (0xFFF2CC, "Cream"),
    (0xE2EFDA, "Mint"),
    (0xDDEBF7, "Pale Blue"),
    (0xEDE1F5, "Lavender"),
];

// ---------------------------------------------------------------- title bar

/// The title bar along the top of the window: the Quick Access Toolbar, the
/// workbook's name, and the window buttons.
pub struct TitleBar {
    shared: Shared,
}

impl TitleBar {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        Self { shared: shared.clone() }
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let state = self.shared.state.clone();
        let (title, can_undo, can_redo) = {
            let s = state.read(cx);
            (s.title(), s.book.can_undo(), s.book.can_redo())
        };

        let quick = |id: &'static str, glyph: &'static str, tip: &'static str, enabled: bool, action: Action| {
            let shared = self.shared.clone();
            qat_button(id, crate::icons::icon(glyph, 15.0, cx), &c)
                .tooltip(Tooltip::text(tip))
                .map(|b| {
                    if enabled {
                        b.on_click(move |_, window, cx| run_action(&shared, action, window, cx))
                    } else {
                        b.opacity(0.32)
                    }
                })
                .into_any_element()
        };
        let buttons = vec![
            quick("qat-save", "save", "Save (Ctrl+S)", true, Action::Save),
            quick("qat-undo", "undo", "Undo (Ctrl+Z)", can_undo, Action::Undo),
            quick("qat-redo", "redo", "Redo (Ctrl+Y)", can_redo, Action::Redo),
        ];

        alterion_shell::ribbon::title_bar(title, buttons, crate::workspace::ask_to_quit(&state), window, cx)
    }
}

/// The two Font boxes, family and size, following the active cell's font.
fn font_boxes(
    state: &Entity<AppState>,
    (family_width, size_width): (f32, f32),
    window: &mut Window,
    cx: &mut Context<Ribbon>,
) -> (Entity<FontBox>, Entity<ComboBox>) {
    let size_now = font_of(state.read(cx)).1;
    let family = {
        let (read, recent, write) = (state.clone(), state.clone(), state.clone());
        let sources = crate::fontlist::Sources {
            current: Box::new(move |cx| font_of(read.read(cx)).0),
            // A workbook's theme fonts are not read, so there are none to offer.
            theme: Box::new(|_| Vec::new()),
            recent: Box::new(move |cx| recent.read(cx).recent_fonts.clone()),
            pick: Box::new(move |family, cx| {
                write.edit(cx, |s| {
                    s.remember_font(family);
                    s.set_font(family);
                });
            }),
        };
        cx.new(|cx| FontBox::new((family_width, 22.0), sources, window, cx))
    };
    let size = {
        let (read, write) = (state.clone(), state.clone());
        cx.new(|cx| {
            ComboBox::new("combo-size", "Size", size_width, &size_now, window, cx)
                .follow(move |cx| font_of(read.read(cx)).1)
                .options(size_options)
                .on_pick(move |value, cx| {
                    if let Ok(points) = value.parse::<f32>()
                        && (1.0..=409.0).contains(&points)
                    {
                        write.edit(cx, |s| s.set_size(points));
                    }
                })
        })
    };
    (family, size)
}

/// The active cell's font family and size, as the boxes show them. A cell
/// with no font of its own is in the workbook's default font, and the box
/// says which one that is.
fn font_of(s: &AppState) -> (String, String) {
    let style = s.active_style();
    let family = style.font.clone().unwrap_or_else(|| s.book.default_font().to_string());
    (family, points_text(style.points()))
}

/// A size as Excel writes it: 11, not 11.0, and 10.5 as it is.
fn points_text(points: f32) -> String {
    if points.fract() == 0.0 { format!("{}", points as i32) } else { format!("{points}") }
}

/// The name Excel's Number Format box shows for a format code.
fn format_name(code: &str) -> String {
    if code.is_empty() || code.eq_ignore_ascii_case("general") {
        return "General".into();
    }
    NUMBER_FORMATS
        .iter()
        .find(|(_, known)| *known == code)
        .map(|(name, _)| name.to_string())
        .unwrap_or_else(|| "Custom".into())
}

// ---------------------------------------------------------------- ribbon

/// What a swatch does when picked: set the colour, or clear it with None.
type SetColour = Rc<dyn Fn(Option<u32>, &mut App)>;

/// Which of the two colour pickers is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paint {
    Text,
    Fill,
}

/// The tab strip and the ribbon body beneath it.
pub struct Ribbon {
    shared: Shared,
    /// The open caret menu and the peek, which the shell's frame keeps.
    frame: RibbonFrame,
    /// The colour picker that is open. It drops from its own button.
    colour: Option<Paint>,
    family: Entity<FontBox>,
    size: Entity<ComboBox>,
}

impl Ribbon {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        let (family, size) = font_boxes(&shared.state, (138.0, 54.0), window, cx);
        Self { shared: shared.clone(), frame: RibbonFrame::default(), colour: None, family, size }
    }

    // ------------------------------------------------------------ Home tab

    /// The Home tab: what somebody filling in a sheet reaches for, in the
    /// order Excel puts it.
    fn home_tab(&self, k: &Kit, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text_colour = self.colour_button(Paint::Text, cx);
        let fill_colour = self.colour_button(Paint::Fill, cx);
        let (bold, italic, underline, strike, wrap, h_align, v_align, format, merged, filtering) = {
            let s = k.host.state.read(cx);
            let style = s.active_style();
            (
                style.bold,
                style.italic,
                style.underline,
                style.strike,
                style.wrap,
                style.h_align,
                style.v_align,
                format_name(style.format_code()),
                s.sheet_ref().merge_at(s.active()).is_some(),
                s.sheet_ref().filter.is_some(),
            )
        };
        let cx: &App = cx;
        let separator = || div().w(px(1.0)).h(px(15.0)).mx(px(4.0)).bg(k.c.line).into_any_element();

        let borders = k.menu(
            ("font-borders", "borders"), "", SMALL,
            vec![
                MenuOption::new("borders", "Bottom Border", "bottom"),
                MenuOption::new("borders", "Top Border", "top"),
                MenuOption::new("borders", "Left Border", "left"),
                MenuOption::new("borders", "Right Border", "right"),
                MenuOption::separator(),
                MenuOption::new("borders", "No Border", "none"),
                MenuOption::new("borders", "All Borders", "all"),
                MenuOption::new("borders", "Outside Borders", "outside"),
                MenuOption::new("borders", "Thick Box Border", "thick"),
                MenuOption::separator(),
                MenuOption::new("borders", "More Borders...", "more"),
            ],
            |shared, value, _, cx| {
                if value == "more" {
                    let page = crate::dialogs::formatcells::BORDER;
                    shared.state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::formatcells::KEY, arg: page }));
                    return;
                }
                let preset = match value {
                    "bottom" => BorderPreset::Bottom,
                    "top" => BorderPreset::Top,
                    "left" => BorderPreset::Left,
                    "right" => BorderPreset::Right,
                    "all" => BorderPreset::All,
                    "outside" => BorderPreset::Outside,
                    "thick" => BorderPreset::ThickBox,
                    _ => BorderPreset::None,
                };
                shared.state.edit(cx, |s| s.borders(preset));
            },
            cx,
        );

        let font = col(vec![
            row(vec![
                div().child(self.family.clone()).into_any_element(),
                div().child(self.size.clone()).into_any_element(),
                k.icon_button("font-grow", "grow-font", "Increase Font Size", act(|s| s.step_size(1)), cx),
                k.icon_button("font-shrink", "shrink-font", "Decrease Font Size", act(|s| s.step_size(-1)), cx),
            ]),
            row(vec![
                k.toggle("font-bold", "bold", "Bold (Ctrl+B)", bold, key(Action::Bold), cx),
                k.toggle("font-italic", "italic", "Italic (Ctrl+I)", italic, key(Action::Italic), cx),
                k.toggle("font-underline", "underline", "Underline (Ctrl+U)", underline, key(Action::Underline), cx),
                k.toggle("font-strike", "strikethrough", "Strikethrough", strike, act(|s| s.toggle_strike()), cx),
                separator(),
                borders,
                fill_colour,
                text_colour,
            ]),
        ]);

        let valign_button = |id: &'static str, glyph: &'static str, tip: &'static str, how: VAlign| {
            k.toggle(id, glyph, tip, v_align == how, act(move |s| s.valign(how)), cx)
        };
        let halign_button = |id: &'static str, glyph: &'static str, tip: &'static str, how: HAlign| {
            k.toggle(id, glyph, tip, h_align == how, act(move |s| s.align(how)), cx)
        };
        let alignment = row(vec![
            col(vec![
                row(vec![
                    valign_button("align-top", "align-top", "Top Align", VAlign::Top),
                    valign_button("align-middle", "align-middle", "Middle Align", VAlign::Center),
                    valign_button("align-bottom", "align-bottom", "Bottom Align", VAlign::Bottom),
                ]),
                row(vec![
                    halign_button("align-left", "align-left", "Align Left", HAlign::Left),
                    halign_button("align-centre", "align-center", "Center", HAlign::Center),
                    halign_button("align-right", "align-right", "Align Right", HAlign::Right),
                    separator(),
                    k.icon_button("align-outdent", "outdent", "Decrease Indent", act(|s| s.indent(-1)), cx),
                    k.icon_button("align-indent", "indent", "Increase Indent", act(|s| s.indent(1)), cx),
                ]),
            ]),
            col(vec![
                k.check("align-wrap", "Wrap Text", wrap, act(|s| s.toggle_wrap()), cx),
                row(vec![
                    k.check("align-merge", "Merge & Center", merged, act(|s| s.merge_and_centre()), cx),
                    k.menu(
                        ("align-merge-menu", "align-merge"), "", SMALL,
                        vec![
                            MenuOption::new("align-merge", "Merge & Center", "centre"),
                            MenuOption::new("align-merge", "Merge Across", "across"),
                            MenuOption::new("align-merge", "Merge Cells", "cells"),
                            MenuOption::new("align-merge", "Unmerge Cells", "unmerge"),
                        ],
                        |shared, value, _, cx| shared.state.edit(cx, |s| match value {
                            "across" => s.merge_cells(true),
                            "cells" => s.merge_cells(false),
                            "unmerge" => s.unmerge_cells(),
                            _ => s.merge_and_centre(),
                        }),
                        cx,
                    ),
                ]),
            ]),
        ]);

        let number = col(vec![
            row(vec![k.menu(
                ("number-format", "hash"), format, SMALL,
                NUMBER_FORMATS.iter().map(|(name, code)| MenuOption::new("hash", name, code)).collect(),
                |shared, code, _, cx| shared.state.edit(cx, |s| s.set_number_format(code)),
                cx,
            )]),
            row(vec![
                k.icon_button("number-currency", "currency", "Accounting Number Format",
                    act(|s| s.set_number_format(NUMBER_FORMATS[3].1)), cx),
                k.icon_button("number-percent", "percent", "Percent Style", act(|s| s.set_number_format("0%")), cx),
                k.icon_button("number-comma", "comma", "Comma Style", act(|s| s.set_number_format("#,##0.00")), cx),
                separator(),
                k.icon_button("number-more", "decimal-plus", "Increase Decimal", act(|s| s.step_decimals(1)), cx),
                k.icon_button("number-less", "decimal-minus", "Decrease Decimal", act(|s| s.step_decimals(-1)), cx),
            ]),
        ]);

        let mut clipboard = vec![
            k.big("home-paste", "paste", "Paste", true, key(Action::Paste), cx),
            col(vec![
                k.small("home-cut", "cut", "Cut", true, key(Action::Cut), cx),
                k.small("home-copy", "copy", "Copy", true, key(Action::Copy), cx),
            ]),
        ];
        clipboard.extend(slot(Slot::HomeClipboard, k, cx));
        let mut groups = vec![
            k.group("Clipboard", clipboard),
            k.group("Font", vec![font]),
            k.group("Alignment", vec![alignment]),
            k.group("Number", vec![number]),
        ];
        groups.extend(slot_group("Styles", Slot::HomeStyles, k, cx));
        let mut editing = vec![
            col(vec![
                autosum_menu(k, SMALL, cx),
                k.menu(
                    ("editing-fill", "fill-down"), "Fill", SMALL,
                    vec![
                        MenuOption::new("fill-down", "Down", "down"),
                        MenuOption::new("fill-down", "Right", "right"),
                    ],
                    |shared, value, window, cx| {
                        let action = if value == "right" { Action::FillRight } else { Action::FillDown };
                        run_action(shared, action, window, cx);
                    },
                    cx,
                ),
                k.menu(
                    ("editing-clear", "clear"), "Clear", SMALL,
                    vec![
                        MenuOption::new("clear", "Clear All", "all"),
                        MenuOption::new("clear", "Clear Formats", "formats"),
                        MenuOption::new("clear", "Clear Contents", "contents"),
                    ],
                    |shared, value, _, cx| {
                        let what = match value {
                            "all" => aos_core::Clear::All,
                            "formats" => aos_core::Clear::Formats,
                            _ => aos_core::Clear::Contents,
                        };
                        shared.state.edit(cx, |s| s.clear(what));
                    },
                    cx,
                ),
            ]),
            sort_menu(k, filtering, cx),
            k.menu(
                ("editing-find", "search"), "Find & Select", LARGE,
                vec![
                    MenuOption::new("search", "Find...", "find"),
                    MenuOption::new("replace", "Replace...", "replace"),
                    MenuOption::new("goto", "Go To...", "goto"),
                    MenuOption::new("goto", "Go To Special...", "special"),
                ],
                |shared, value, window, cx| {
                    if value == "special" {
                        shared.state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::gotospecial::KEY, arg: 0 }));
                        return;
                    }
                    let action = match value {
                        "replace" => Action::Replace,
                        "goto" => Action::GoTo,
                        _ => Action::Find,
                    };
                    run_action(shared, action, window, cx);
                },
                cx,
            ),
        ];
        editing.extend(slot(Slot::HomeEditing, k, cx));
        groups.extend([
            k.group("Cells", vec![
                k.menu(
                    ("cells-insert", "rows-insert"), "Insert", LARGE,
                    vec![
                        MenuOption::new("rows-insert", "Insert Cells, Shift Down", "cells-down"),
                        MenuOption::new("cols-insert", "Insert Cells, Shift Right", "cells-right"),
                        MenuOption::separator(),
                        MenuOption::new("rows-insert", "Insert Sheet Rows", "rows"),
                        MenuOption::new("cols-insert", "Insert Sheet Columns", "cols"),
                        MenuOption::separator(),
                        MenuOption::new("plus", "Insert Sheet", "sheet"),
                    ],
                    |shared, value, _, cx| shared.state.edit(cx, |s| match value {
                        "cells-down" => s.insert_cells(true),
                        "cells-right" => s.insert_cells(false),
                        "rows" => s.insert_rows(),
                        "cols" => s.insert_cols(),
                        _ => s.add_sheet(),
                    }),
                    cx,
                ),
                k.menu(
                    ("cells-delete", "trash"), "Delete", LARGE,
                    vec![
                        MenuOption::new("trash", "Delete Cells, Shift Up", "cells-up"),
                        MenuOption::new("trash", "Delete Cells, Shift Left", "cells-left"),
                        MenuOption::separator(),
                        MenuOption::new("trash", "Delete Sheet Rows", "rows"),
                        MenuOption::new("trash", "Delete Sheet Columns", "cols"),
                        MenuOption::separator(),
                        MenuOption::new("trash", "Delete Sheet", "sheet"),
                    ],
                    |shared, value, _, cx| shared.state.edit(cx, |s| match value {
                        "cells-up" => s.delete_cells(true),
                        "cells-left" => s.delete_cells(false),
                        "rows" => s.delete_rows(),
                        "cols" => s.delete_cols(),
                        _ => {
                            let sheet = s.sheet;
                            s.delete_sheet(sheet);
                        }
                    }),
                    cx,
                ),
                k.menu(
                    ("cells-format", "column-settings"), "Format", LARGE,
                    vec![
                        MenuOption::new("column-settings", "Row Height...", "row-height"),
                        MenuOption::new("column-settings", "AutoFit Row Height", "fit-rows"),
                        MenuOption::new("column-settings", "Column Width...", "col-width"),
                        MenuOption::new("column-settings", "AutoFit Column Width", "fit-cols"),
                        MenuOption::separator(),
                        MenuOption::new("eye-off", "Hide Rows", "hide-rows"),
                        MenuOption::new("eye-off", "Hide Columns", "hide-cols"),
                        MenuOption::new("eye", "Unhide Rows", "unhide-rows"),
                        MenuOption::new("eye", "Unhide Columns", "unhide-cols"),
                        MenuOption::separator(),
                        MenuOption::new("text-styles", "Format Cells...", "cells"),
                    ],
                    |shared, value, window, cx| match value {
                        "row-height" => shared.state.edit(cx, |s| s.dialog = Some(Dialog::RowHeight)),
                        "fit-rows" | "fit-cols" => {
                            let r = shared.state.read(cx).selection.current();
                            if value == "fit-rows" {
                                crate::grid::autofit_rows(&shared.state, r.start.row, r.end.row, window, cx);
                            } else {
                                crate::grid::autofit_cols(&shared.state, r.start.col, r.end.col, window, cx);
                            }
                        }
                        "col-width" => shared.state.edit(cx, |s| s.dialog = Some(Dialog::ColumnWidth)),
                        "hide-rows" => shared.state.edit(cx, |s| s.hide(true)),
                        "hide-cols" => shared.state.edit(cx, |s| s.hide(false)),
                        "unhide-rows" => shared.state.edit(cx, |s| s.unhide(true)),
                        "unhide-cols" => shared.state.edit(cx, |s| s.unhide(false)),
                        _ => run_action(shared, Action::FormatCells, window, cx),
                    },
                    cx,
                ),
            ]),
            k.group("Editing", editing),
        ]);
        groups
    }

    /// The Font Color or Fill Color command, drawn the way Office draws one:
    /// the glyph with a bar of the current colour beneath it, so the button
    /// says what it will apply.
    fn colour_button(&self, paint: Paint, cx: &mut Context<Self>) -> AnyElement {
        let c = *cx.colours();
        let style = self.shared.state.read(cx).active_style().clone();
        let (current, glyph, tip, id) = match paint {
            Paint::Text => (style.color, "font-color", "Font Color", "colour-font"),
            Paint::Fill => (style.fill, "fill-color", "Fill Color", "colour-fill"),
        };
        let swatch = current.map(crate::grid::rgb).unwrap_or(match paint {
            Paint::Text => c.ink,
            Paint::Fill => gpui::transparent_black(),
        });
        let was_open = self.colour == Some(paint);
        let this = cx.entity().downgrade();

        let button = div()
            .id(id)
            .w(px(22.0))
            .h(px(21.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(px(3.0))
            .hover(move |s| s.bg(c.hover).border_color(c.line))
            .active(move |s| s.bg(c.pressed))
            .tooltip(Tooltip::text(tip))
            .on_mouse_down(MouseButton::Left, {
                let this = this.clone();
                move |_, _, cx| {
                    let _ = this.update(cx, |r, cx| {
                        r.colour = if was_open { None } else { Some(paint) };
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .child(crate::icons::icon(glyph, 15.0, cx))
            .child(div().w(px(15.0)).h(px(3.0)).rounded(px(1.0)).border_1().border_color(c.line).bg(swatch));

        let pop = was_open.then(|| {
            let state = self.shared.state.clone();
            let set: SetColour = Rc::new(move |value, cx| {
                state.edit(cx, |s| match paint {
                    Paint::Text => s.set_text_colour(value),
                    Paint::Fill => s.set_fill(value),
                })
            });
            let close: Rc<dyn Fn(&mut App)> = {
                let this = this.clone();
                Rc::new(move |cx| {
                    let _ = this.update(cx, |r, cx| {
                        r.colour = None;
                        cx.notify();
                    });
                })
            };
            let chips: Vec<AnyElement> = SWATCHES
                .iter()
                .map(|(value, name)| {
                    let (set, close, value) = (set.clone(), close.clone(), *value);
                    div()
                        .id(SharedString::from(format!("chip-{value:06x}")))
                        .size(px(18.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(c.line)
                        .bg(crate::grid::rgb(value))
                        .hover(move |s| s.border_2().border_color(c.accent))
                        .tooltip(Tooltip::text(*name))
                        .on_click(move |_, _, cx| {
                            set(Some(value), cx);
                            close(cx);
                        })
                        .into_any_element()
                })
                .collect();
            let clear = {
                let (set, close) = (set.clone(), close.clone());
                div()
                    .id("colour-clear")
                    .w_full()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .text_center()
                    .whitespace_nowrap()
                    .text_size(px(10.5))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    .on_click(move |_, _, cx| {
                        set(None, cx);
                        close(cx);
                    })
                    .child(match paint {
                        Paint::Text => "Automatic",
                        Paint::Fill => "No Fill",
                    })
            };
            let more = {
                let (state, close) = (self.shared.state.clone(), close.clone());
                let page = match paint {
                    Paint::Text => crate::dialogs::formatcells::FONT,
                    Paint::Fill => crate::dialogs::formatcells::FILL,
                };
                div()
                    .id("colour-more")
                    .w_full()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .text_center()
                    .whitespace_nowrap()
                    .text_size(px(10.5))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.ink))
                    .on_click(move |_, _, cx| {
                        close(cx);
                        state.edit(cx, |s| {
                            s.dialog = Some(Dialog::Panel { key: crate::dialogs::formatcells::KEY, arg: page })
                        });
                    })
                    .child("More Colours...")
            };
            let dismiss = close.clone();
            crate::floating::popover_below(
                div()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(div().w(px(114.0)).flex().flex_wrap().gap(px(5.0)).children(chips))
                    .child(clear)
                    .child(more),
                move |_, cx| dismiss(cx),
                cx,
            )
        });

        div().relative().flex_none().child(button).children(pop).into_any_element()
    }

}

impl RibbonView for Ribbon {
    type Host = Shared;

    fn host(&self) -> &Shared {
        &self.shared
    }

    fn frame(&mut self) -> &mut RibbonFrame {
        &mut self.frame
    }

    fn frame_ref(&self) -> &RibbonFrame {
        &self.frame
    }

    fn groups(&mut self, tab: RibbonTab, k: &Kit, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match tab {
            RibbonTab::Home => self.home_tab(k, cx),
            RibbonTab::Insert => insert_tab(k, cx),
            RibbonTab::PageLayout => page_layout_tab(k, cx),
            RibbonTab::Formulas => formulas_tab(k, cx),
            RibbonTab::Data => data_tab(k, cx),
            RibbonTab::Review => review_tab(k, cx),
            RibbonTab::View => view_tab(k, cx),
            RibbonTab::Help => help_tab(k, cx),
        }
    }

    /// A picker of this ribbon that is down, so a peeked ribbon does not go
    /// up under it.
    fn something_open(&self, cx: &App) -> bool {
        self.colour.is_some() || self.family.read(cx).is_open() || self.size.read(cx).is_open()
    }
}

/// The tabs, read from and written to the workbook's state.
impl RibbonHost for Shared {
    type Tab = RibbonTab;

    fn tabs(&self) -> &'static [RibbonTab] {
        RibbonTab::shown()
    }

    fn label(&self, tab: RibbonTab) -> &'static str {
        tab.label()
    }

    fn current(&self, cx: &App) -> RibbonTab {
        self.state.read(cx).tab
    }

    fn select(&self, tab: RibbonTab, cx: &mut App) {
        self.state.edit(cx, |s| s.tab = tab);
    }

    fn collapsed(&self, cx: &App) -> bool {
        self.state.read(cx).ribbon_collapsed
    }

    fn set_collapsed(&self, collapsed: bool, cx: &mut App) {
        self.state.edit(cx, |s| s.ribbon_collapsed = collapsed);
    }

    fn open_file_menu(&self, cx: &mut App) {
        self.state.edit(cx, |s| s.backstage = Some(BackstagePage::Info));
    }
}

/// The AutoSum command: Sum when pressed, the others from its list.
fn autosum_menu(k: &Kit, fit: Fit, cx: &App) -> AnyElement {
    k.menu(
        ("autosum", "sigma"), "AutoSum", fit,
        ["SUM", "AVERAGE", "COUNT", "MAX", "MIN"]
            .iter()
            .map(|name| {
                let label = match *name {
                    "SUM" => "Sum",
                    "AVERAGE" => "Average",
                    "COUNT" => "Count Numbers",
                    "MAX" => "Max",
                    _ => "Min",
                };
                MenuOption::new("sigma", label, name)
            })
            .collect(),
        |shared, name, _, cx| shared.state.edit(cx, |s| s.autosum(name)),
        cx,
    )
}

/// Sort & Filter, as the Home tab carries it.
fn sort_menu(k: &Kit, filtering: bool, cx: &App) -> AnyElement {
    k.menu(
        ("sort-filter", "sort"), "Sort & Filter", LARGE,
        vec![
            MenuOption::new("sort-asc", "Sort A to Z", "asc"),
            MenuOption::new("sort-desc", "Sort Z to A", "desc"),
            MenuOption::new("sort", "Custom Sort...", "custom"),
            MenuOption::separator(),
            MenuOption::new("filter", if filtering { "Clear Filter" } else { "Filter" }, "filter"),
        ],
        |shared, value, _, cx| shared.state.edit(cx, |s| match value {
            "asc" => s.sort(true),
            "desc" => s.sort(false),
            "custom" => crate::dialogs::sort::open(s),
            _ => s.toggle_filter(),
        }),
        cx,
    )
}

// ---------------------------------------------------------- Insert tab

/// The Insert tab. Excel's is mostly charts, pictures and tables, none of
/// which this version has yet, so it holds what can be inserted today: rows,
/// columns, sheets and functions. A tab of controls that cannot do anything
/// would say "not yet" in a way that reads as broken.
fn insert_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    let mut groups: Vec<AnyElement> = slot_group("Tables", Slot::InsertTables, k, cx).into_iter().collect();
    groups.extend([
        k.group("Cells", vec![
            k.big("insert-rows", "rows-insert", "Rows", true, act(|s| s.insert_rows()), cx),
            k.big("insert-cols", "cols-insert", "Columns", true, act(|s| s.insert_cols()), cx),
            k.big("insert-sheet", "plus", "Sheet", true, act(|s| s.add_sheet()), cx),
        ]),
        k.group("Functions", vec![
            k.big("insert-function", "function", "Function", true, key(Action::InsertFunction), cx),
        ]),
    ]);
    groups.extend(
        [
            slot_group("Charts", Slot::InsertCharts, k, cx),
            slot_group("Links", Slot::InsertLinks, k, cx),
            slot_group("Comments", Slot::InsertComments, k, cx),
            slot_group("Text", Slot::InsertText, k, cx),
        ]
        .into_iter()
        .flatten(),
    );
    groups
}

// -------------------------------------------------------- Formulas tab

/// The categories of the Function Library, and a few of each, the way
/// Excel's buttons drop them. Picking one starts a formula in the active cell.
const LIBRARY: [(&str, &str, &[&str]); 6] = [
    ("lib-financial", "Financial", &["FV", "IRR", "NPV", "PMT", "PV", "RATE"]),
    ("lib-logical", "Logical", &["AND", "IF", "IFERROR", "IFS", "NOT", "OR", "XOR"]),
    ("lib-text", "Text", &[
        "CONCAT", "FIND", "LEFT", "LEN", "LOWER", "MID", "PROPER", "RIGHT", "SEARCH", "SUBSTITUTE",
        "TEXT", "TEXTJOIN", "TRIM", "UPPER", "VALUE",
    ]),
    ("lib-date", "Date & Time", &[
        "DATE", "DAY", "EDATE", "EOMONTH", "MONTH", "NETWORKDAYS", "NOW", "TODAY", "WEEKDAY", "YEAR",
    ]),
    ("lib-lookup", "Lookup & Reference", &[
        "CHOOSE", "HLOOKUP", "INDEX", "MATCH", "VLOOKUP", "XLOOKUP", "XMATCH",
    ]),
    ("lib-math", "Math & Trig", &[
        "ABS", "INT", "MOD", "POWER", "RAND", "RANDBETWEEN", "ROUND", "ROUNDDOWN", "ROUNDUP",
        "SQRT", "SUM", "SUMIF", "SUMIFS",
    ]),
];

/// Start a formula in the active cell with the function named, the caret
/// inside its brackets.
fn start_function(shared: &Shared, name: &str, window: &mut Window, cx: &mut App) {
    crate::editing::begin(shared, Some(format!("={name}(")), true, window, cx);
}

fn formulas_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    let show_formulas = k.host.state.read(cx).show_formulas;
    let calc = k.host.state.read(cx).book.calc_options();
    let calc_options = vec![
        MenuOption::new("calculate", "Automatic", "auto").checked(!calc.manual),
        MenuOption::new("calculate", "Manual", "manual").checked(calc.manual),
        MenuOption::separator(),
        MenuOption::new("calculate", "Enable Iterative Calculation", "iterate").checked(calc.iterate),
    ];
    let mut library: Vec<AnyElement> = LIBRARY
        .iter()
        .map(|(id, caption, names)| {
            k.menu(
                (*id, "function"), *caption, SMALL,
                names.iter().map(|name| MenuOption::new("function", name, name)).collect(),
                start_function,
                cx,
            )
        })
        .collect();
    let second = library.split_off(3);
    vec![
        k.group("Function Library", vec![
            k.big("formulas-insert", "function", "Insert Function", true, key(Action::InsertFunction), cx),
            autosum_menu(k, LARGE, cx),
            col(library),
            col(second),
        ]),
        k.group("Defined Names", [
            k.big("formulas-define", "tag", "Define Name", true,
                act(|s| s.dialog = Some(Dialog::DefineName)), cx),
        ].into_iter().chain(slot(Slot::FormulasNames, k, cx)).collect()),
        k.group("Formula Auditing", [col(vec![
            k.check("formulas-show", "Show Formulas", show_formulas,
                act(|s| s.show_formulas = !s.show_formulas), cx),
        ])].into_iter().chain(slot(Slot::FormulasAuditing, k, cx)).collect()),
        k.group("Calculation", vec![
            k.menu(
                ("formulas-calc-options", "calculate"), "Calculation Options", LARGE, calc_options,
                |shared, value, _, cx| shared.state.edit(cx, |s| {
                    let mut o = s.book.calc_options();
                    match value {
                        "auto" => o.manual = false,
                        "manual" => o.manual = true,
                        _ => o.iterate = !o.iterate,
                    }
                    s.book.set_calc_options(o);
                }),
                cx,
            ),
            k.big("formulas-calc", "calculate", "Calculate Now", true, key(Action::Recalculate), cx),
        ]),
    ]
}

// ------------------------------------------------------------ Data tab

fn data_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    let filtering = k.host.state.read(cx).sheet_ref().filter.is_some();
    let mut sort_filter = vec![
        col(vec![
            k.small("data-sort-asc", "sort-asc", "Sort A to Z", true, act(|s| s.sort(true)), cx),
            k.small("data-sort-desc", "sort-desc", "Sort Z to A", true, act(|s| s.sort(false)), cx),
        ]),
        k.big("data-sort", "sort", "Sort", true, act(crate::dialogs::sort::open), cx),
        k.big("data-filter", "filter", if filtering { "Clear Filter" } else { "Filter" }, true,
            act(|s| s.toggle_filter()), cx),
    ];
    sort_filter.extend(slot(Slot::DataSortFilter, k, cx));
    let mut groups = vec![k.group("Sort & Filter", sort_filter)];
    groups.extend(slot_group("Data Tools", Slot::DataTools, k, cx));
    groups.extend(crate::outline::ribbon(k, cx));
    groups
}

// ----------------------------------------------------- Page Layout tab

/// The Page Layout tab, WP8's: shown once `pagelayout::READY`.
fn page_layout_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    [
        slot_group("Page Setup", Slot::PageSetup, k, cx),
        slot_group("Scale to Fit", Slot::PageScale, k, cx),
        slot_group("Sheet Options", Slot::PageSheetOptions, k, cx),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// ---------------------------------------------------------- Review tab

/// The Review tab, WP9's with WP7's comments and notes: shown once
/// `review::READY`.
fn review_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    [
        slot_group("Proofing", Slot::ReviewProofing, k, cx),
        slot_group("Comments", Slot::ReviewComments, k, cx),
        slot_group("Notes", Slot::ReviewNotes, k, cx),
        slot_group("Protect", Slot::ReviewProtect, k, cx),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// ------------------------------------------------------------ View tab

/// The View tab: how the sheet is shown, which changes nothing in it.
fn view_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    let (zoom, gridlines, formula_bar, headings, frozen) = {
        let s = k.host.state.read(cx);
        (s.zoom, s.sheet_ref().show_gridlines, s.show_formula_bar, s.show_headings, s.sheet_ref().freeze.is_some())
    };
    let mut zoom_options: Vec<MenuOption> = ZOOM_STEPS
        .iter()
        .map(|step| MenuOption::new("zoom-in", &format!("{step}%"), &step.to_string()))
        .collect();
    zoom_options.reverse();
    let mut groups: Vec<AnyElement> = slot_group("Workbook Views", Slot::ViewWorkbook, k, cx).into_iter().collect();
    groups.extend([
        k.group("Show", vec![col(vec![
            k.check("view-gridlines", "Gridlines", gridlines, act(|s| s.toggle_gridlines()), cx),
            k.check("view-formula-bar", "Formula Bar", formula_bar,
                act(|s| s.show_formula_bar = !s.show_formula_bar), cx),
            k.check("view-headings", "Headings", headings, act(|s| s.show_headings = !s.show_headings), cx),
        ])]),
        k.group("Zoom", vec![
            k.big("view-zoom-in", "zoom-in", "Zoom In", true, key(Action::ZoomIn), cx),
            k.big("view-zoom-out", "zoom-out", "Zoom Out", true, key(Action::ZoomOut), cx),
            col(vec![
                k.menu(
                    ("view-zoom-level", "zoom-in"), format!("{zoom}%"), SMALL, zoom_options,
                    |shared, value, _, cx| {
                        if let Ok(step) = value.parse::<u16>() {
                            shared.state.edit(cx, |s| s.zoom = step);
                        }
                    },
                    cx,
                ),
                k.small("view-zoom-100", "scale", "100%", zoom != 100, act(|s| s.zoom = 100), cx),
                k.small("view-zoom-selection", "zoom-in", "Zoom to Selection", true, act(|s| s.zoom_to_selection()), cx),
            ]),
        ]),
        k.group("Window", vec![k.menu(
            ("view-freeze", "freeze"), "Freeze Panes", LARGE,
            vec![
                MenuOption::new("freeze", if frozen { "Unfreeze Panes" } else { "Freeze Panes" }, "here"),
                MenuOption::new("freeze", "Freeze Top Row", "row"),
                MenuOption::new("freeze", "Freeze First Column", "col"),
            ],
            move |shared, value, _, cx| shared.state.edit(cx, |s| match value {
                "row" => s.freeze(Some(aos_core::CellRef::new(1, 0))),
                "col" => s.freeze(Some(aos_core::CellRef::new(0, 1))),
                _ if frozen => s.freeze(None),
                _ => s.freeze_here(),
            }),
            cx,
        )]),
        k.group("Appearance", vec![k.menu(
            ("view-theme", "theme"), "Theme", LARGE,
            vec![
                MenuOption::new("theme", "Match the system", "system"),
                MenuOption::new("theme", "Light", "light"),
                MenuOption::new("theme", "Dark", "dark"),
            ],
            |shared, value, _, cx| {
                let choice = match value {
                    "light" => ThemeChoice::Light,
                    "dark" => ThemeChoice::Dark,
                    _ => ThemeChoice::System,
                };
                shared.state.edit(cx, |s| s.theme = choice);
            },
            cx,
        )]),
    ]);
    groups
}

// ------------------------------------------------------------ Help tab

fn help_tab(k: &Kit, cx: &mut App) -> Vec<AnyElement> {
    vec![k.group("Help", vec![
        k.big("help-about", "info-circle", "About", true,
            act(|s| s.backstage = Some(BackstagePage::About)), cx),
        k.big("help-keys", "settings", "Keyboard Shortcuts", true, act(|s| {
            s.options_page = crate::state::OptionsPage::Keyboard;
            s.backstage = Some(BackstagePage::Options);
        }), cx),
    ])]
}
impl Render for Ribbon {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        alterion_shell::ribbon::render(self, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_list_is_in_order_and_parses() {
        let sizes: Vec<f32> = FONT_SIZES.iter().map(|size| size.parse().unwrap()).collect();
        assert!(sizes.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_size_is_written_as_excel_writes_it() {
        assert_eq!(points_text(11.0), "11");
        assert_eq!(points_text(10.5), "10.5");
    }

    #[test]
    fn every_offered_format_is_named_back_and_unknown_ones_are_custom() {
        for (name, code) in NUMBER_FORMATS {
            assert_eq!(format_name(code), *name);
        }
        assert_eq!(format_name(""), "General");
        assert_eq!(format_name("0.000"), "Custom");
    }

    #[test]
    fn every_function_the_library_offers_is_one_the_engine_knows() {
        for (_, _, names) in LIBRARY {
            for name in names {
                assert!(aos_core::formula::FUNCTIONS.contains(name), "{name} is not a function");
            }
        }
    }

    #[test]
    fn the_swatches_are_distinct() {
        let mut seen: Vec<u32> = SWATCHES.iter().map(|(value, _)| *value).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), SWATCHES.len());
    }
}
