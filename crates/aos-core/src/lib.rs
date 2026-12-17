//! The non-GUI core of Alterion Open Sheets: the workbook model, the formula
//! engine, number formats, editing with undo, file input and output, and
//! printing to PDF.
//!
//! # Layout
//!
//! - `addr`, `value`, `style`, `date`: the vocabulary (cell addresses, cell
//!   values and errors, interned styles, Excel serial dates).
//! - `sheet`: sparse cell storage and row/column sizing.
//! - `numfmt`: Excel number format codes, for display and for `TEXT`.
//! - `formula`: lexer, parser, evaluator and the function library.
//! - `calc`: the dependency graph that decides what to recalculate.
//! - `book`: the workbook, its views and its undo history; the editing
//!   operations live in `edit` (contents) and `structure` (shape).
//! - `io`, `print`, `templates`.
//! - The Excel parity work packages, each in its own module (see
//!   `docs/EXCEL-PARITY.md`, "P0 handoff"): `rules` (WP1), `data` (WP2),
//!   `chart` (WP3), `pivot` (WP4), `formula::{stats, text_more, array}`
//!   (WP5), `table` and `formula::structured` (WP6), `notes` (WP7), `print`
//!   (WP8), `protect` (WP9), `rich` and `io::keep` (WP11), `paste` (WP12).
//!   `decor` and `io::parts` are the hooks they plug into.
//!
//! # Storage
//!
//! Each sheet keeps its cells column by column (`BTreeMap<col,
//! BTreeMap<row, Cell>>`). Formulas mostly read tall slices of a column
//! (`SUM(A1:A100000)`), which become a range walk in one inner map, and
//! inserting rows is a `split_off` per column rather than a rehash of every
//! cell. Empty cells are never stored, so a million rows cost only what is in
//! them.
//!
//! # File libraries
//!
//! - .xlsx is read by a direct OOXML reader over `zip` and `quick-xml`
//!   (`io::xlsx_read`), because calamine exposes values and formulas but not
//!   styles, column widths, merges or panes, and umya-spreadsheet builds a
//!   second heavyweight object model and pulls in many dependencies. The
//!   parts a spreadsheet needs are few and well specified.
//! - .xlsx is written with `rust_xlsxwriter`, which produces files Excel
//!   opens without repair; the 1904 date flag it lacks is patched in after.
//! - .xls and .ods are read with `calamine` (values and formulas).
//! - .ods is written by a small writer of our own; CSV and TSV are our own.

mod addr;
mod book;
mod calc;
pub mod chart;
pub mod data;
mod date;
mod decor;
mod edit;
pub mod formula;
mod input;
pub mod io;
pub mod notes;
pub mod numfmt;
pub mod outline;
pub mod paste;
pub mod pivot;
pub mod print;
pub mod protect;
pub mod rich;
pub mod rules;
mod sheet;
mod structure;
mod style;
pub mod table;
pub mod templates;
mod value;
pub mod whatif;

pub use addr::{CellRef, MAX_COLS, MAX_ROWS, Range, col_index, col_name};
pub use book::{Book, BookParts, CalcOptions, CellView, Clear, Clip, DefinedName, FindOptions, SheetMeta};
pub use decor::{DataBar, Decoration};
pub use io::{FileFormat, open, save};
pub use numfmt::Formatted;
pub use print::{Margins, PageCut, PageGrid, Paper, PrintSetup, SheetPrint, export_pdf, export_pdf_named, page_grid, page_size_pt, paginate};
pub use sheet::{AutoFilter, Axis, Cell, Sheet};
pub use style::{Border, BorderStyle, Borders, HAlign, Rgb, Style, StyleId, VAlign, set_default_font};
pub use value::{CellError, Value};

/// The application's name, for window titles and file metadata.
pub const APP_NAME: &str = "Alterion Open Sheets";
