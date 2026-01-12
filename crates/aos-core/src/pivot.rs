//! Pivot tables and their caches.
//!
//! Owned by WP4 (with `aos-app/src/pivotpane.rs`). P0 stub: the model is
//! empty and the .xlsx hooks do nothing. rust_xlsxwriter cannot write pivot
//! tables, so WP4 writes them into the finished archive in `patch_xlsx`.

use rust_xlsxwriter::{Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::Range;
use crate::book::{Book, BookParts};
use crate::io::parts::{BookSource, SheetSource};
use crate::sheet::{Sheet, SheetPart};

/// The pivot tables placed on one sheet. Changed through `Book::edit_meta`
/// (`m.pivots`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetPivots {
    pub tables: Vec<PivotTable>,
}

/// One pivot table: its name and the cells its report covers.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PivotTable {
    pub name: String,
    pub location: Range,
}

/// The data a pivot table summarises, kept once per workbook in
/// `BookParts::pivot_caches` and changed through `Book::edit_parts`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PivotCache {}

/// Locations move with inserted and deleted rows and columns: WP4 overrides.
impl SheetPart for SheetPivots {}

/// Read the pivot tables a worksheet part points at.
pub(crate) fn read_xlsx(_src: &mut SheetSource, _sheet: &mut Sheet) -> Result<(), String> {
    Ok(())
}

/// Read the workbook's pivot caches.
pub(crate) fn read_caches(_src: &mut BookSource, _parts: &mut BookParts) -> Result<(), String> {
    Ok(())
}

/// Anything per sheet rust_xlsxwriter can carry for a pivot table.
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut Worksheet) -> Result<(), XlsxError> {
    Ok(())
}

/// Whether the finished archive needs pivot parts added.
pub(crate) fn wants_patch(_book: &Book) -> bool {
    false
}

/// Add pivot tables and caches to the finished archive, as (part name,
/// bytes); content types and relationships are WP4's to add too.
pub(crate) fn patch_xlsx(_book: &Book, _files: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    Ok(())
}
