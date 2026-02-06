//! Sheet and workbook protection, with Excel's password hashes, Allow Edit
//! Ranges, and password encryption of the whole file.
//!
//! What a protected sheet refuses is decided here, in [`check`], for every
//! kind of edit Excel's Protect Sheet dialog names; the edits call it (see
//! the WP9 hooks) and [`take_refusal`] hands the interface the message Excel
//! gives. Whether a cell is locked or its formula hidden is part of its
//! style (`Style::unlocked`, `Style::hidden`), as Format Cells > Protection
//! has it.
//!
//! Passwords are kept only as hashes, written the way Excel 2013 and later
//! write them: SHA-512 over a random 16 byte salt and the password in
//! UTF-16, hashed again 100000 times, each round followed by its number
//! (MS-OFFCRYPTO 2.4.2.4). Files from older versions carry the 16-bit hash
//! of `password="83AF"`; it is read, checked and written back as it was.
//!
//! The one password that is kept as typed is the one a workbook is
//! encrypted with, because saving has to encrypt again; it is never
//! serialised and never printed (see [`Secret`]).

pub mod crypt;

use std::cell::RefCell;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rust_xlsxwriter::{Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, BookParts};
use crate::io::parts::{BookSource, SheetSource};
use crate::io::xml::{Node, esc, tree};
use crate::sheet::{Sheet, SheetPart};
use crate::style::StyleId;

/// What Excel says when an edit reaches a locked cell of a protected sheet,
/// or a command the sheet's protection does not allow.
pub const PROTECTED: &str = "The cell or chart you're trying to change is on a protected sheet. To make a change, unprotect the sheet. You might be requested to enter a password.";

/// What is said when a sheet command meets a protected workbook structure.
pub const STRUCTURE: &str = "The workbook's structure is protected, so sheets cannot be added, deleted, moved, renamed, hidden or unhidden. To change it, unprotect the workbook (Review > Protect Workbook).";

/// What Excel says when a password does not match.
pub const WRONG_PASSWORD: &str =
    "The password you supplied is not correct. Verify that the CAPS LOCK key is off and be sure to use the correct capitalization.";

/// What opening an encrypted workbook without its password says; the
/// interface asks for the password when it sees this.
pub const NEEDS_PASSWORD: &str = "This workbook is encrypted with a password.";

/// How many times a new password is hashed, as Excel does.
pub const SPIN_COUNT: u32 = 100_000;

/// The most spins a file may ask for. The schema allows no more, and more
/// would let a crafted file hold the application hashing for hours.
const MAX_SPINS: u32 = 10_000_000;

/// More cells than this in one range are judged by their row and column
/// styles instead of one by one.
const SCAN_LIMIT: u64 = 1 << 18;

// ------------------------------------------------------------ passwords

/// A password as a file keeps it: never the password itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Password {
    /// The 16-bit hash Excel 2010 and earlier wrote (`password="83AF"`).
    Legacy(u16),
    /// `algorithmName`, `hashValue`, `saltValue` and `spinCount`, base64 as
    /// written.
    Hashed { algorithm: String, hash: String, salt: String, spins: u32 },
}

impl Password {
    /// A new password hashed as Excel hashes one: SHA-512, a fresh random
    /// salt, [`SPIN_COUNT`] spins.
    pub fn new(password: &str) -> Result<Password, String> {
        let salt = crypt::random(16).map_err(|e| e.to_string())?;
        Ok(Password::with_salt(password, &salt, SPIN_COUNT))
    }

    /// A SHA-512 hash with a given salt and spin count.
    pub fn with_salt(password: &str, salt: &[u8], spins: u32) -> Password {
        let hash = spun(crypt::Hash::Sha512, salt, password, spins);
        Password::Hashed { algorithm: "SHA-512".into(), hash: BASE64.encode(hash), salt: BASE64.encode(salt), spins }
    }

    /// Whether `password` is the one this was made from. A hash this cannot
    /// compute (an unknown algorithm, too many spins) matches nothing.
    pub fn verify(&self, password: &str) -> bool {
        match self {
            Password::Legacy(h) => legacy_hash(password) == *h,
            Password::Hashed { algorithm, hash, salt, spins } => {
                let (Some(kind), Ok(want), Ok(salt)) = (crypt::Hash::named(algorithm), BASE64.decode(hash), BASE64.decode(salt)) else {
                    return false;
                };
                *spins <= MAX_SPINS && spun(kind, &salt, password, *spins) == want
            }
        }
    }
}

/// The salted password hashed, then hashed again `spins` times with each
/// round's number after it (MS-OFFCRYPTO 2.4.2.4, the ISO write protection
/// method; file encryption puts the number before instead).
fn spun(kind: crypt::Hash, salt: &[u8], password: &str, spins: u32) -> Vec<u8> {
    let mut h = kind.digest(&[salt, &crypt::utf16le(password)]);
    for round in 0..spins {
        h = kind.digest(&[&h, &round.to_le_bytes()]);
    }
    h
}

/// Excel's old 16-bit password hash, which `password` attributes hold as
/// four hex digits. Characters past Latin-1 count by their low byte.
pub fn legacy_hash(password: &str) -> u16 {
    let units: Vec<u16> = password.encode_utf16().collect();
    if units.is_empty() {
        return 0;
    }
    let mut hash: u16 = 0;
    for unit in units.iter().rev() {
        hash = ((hash >> 14) & 0x01) | ((hash << 1) & 0x7FFF);
        hash ^= unit & 0xFF;
    }
    hash = ((hash >> 14) & 0x01) | ((hash << 1) & 0x7FFF);
    hash ^ units.len() as u16 ^ 0xCE4B
}

/// A password held as typed, for encrypting the file again on save. It is
/// not printed by `Debug` and not serialised.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

// ---------------------------------------------------------------- model

/// The "Allow all users of this worksheet to" list of Protect Sheet, in its
/// order. True: allowed while the sheet is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub select_locked: bool,
    pub select_unlocked: bool,
    pub format_cells: bool,
    pub format_columns: bool,
    pub format_rows: bool,
    pub insert_columns: bool,
    pub insert_rows: bool,
    pub insert_hyperlinks: bool,
    pub delete_columns: bool,
    pub delete_rows: bool,
    pub sort: bool,
    pub auto_filter: bool,
    pub pivot_tables: bool,
    pub objects: bool,
    pub scenarios: bool,
}

/// What Protect Sheet ticks to start with: selecting, nothing else.
impl Default for Allow {
    fn default() -> Self {
        Allow::from_list([true, true, false, false, false, false, false, false, false, false, false, false, false, false, false])
    }
}

/// The permissions as Protect Sheet lists them, with the `sheetProtection`
/// attribute each is written as and that attribute's default.
pub const PERMISSIONS: [(&str, &str, bool); 15] = [
    ("Select locked cells", "selectLockedCells", false),
    ("Select unlocked cells", "selectUnlockedCells", false),
    ("Format cells", "formatCells", true),
    ("Format columns", "formatColumns", true),
    ("Format rows", "formatRows", true),
    ("Insert columns", "insertColumns", true),
    ("Insert rows", "insertRows", true),
    ("Insert hyperlinks", "insertHyperlinks", true),
    ("Delete columns", "deleteColumns", true),
    ("Delete rows", "deleteRows", true),
    ("Sort", "sort", true),
    ("Use AutoFilter", "autoFilter", true),
    ("Use PivotTable & PivotChart", "pivotTables", true),
    ("Edit objects", "objects", false),
    ("Edit scenarios", "scenarios", false),
];

impl Allow {
    /// The permissions in [`PERMISSIONS`] order.
    pub fn list(&self) -> [bool; 15] {
        [
            self.select_locked,
            self.select_unlocked,
            self.format_cells,
            self.format_columns,
            self.format_rows,
            self.insert_columns,
            self.insert_rows,
            self.insert_hyperlinks,
            self.delete_columns,
            self.delete_rows,
            self.sort,
            self.auto_filter,
            self.pivot_tables,
            self.objects,
            self.scenarios,
        ]
    }

    /// The permissions from a list in [`PERMISSIONS`] order.
    pub fn from_list(l: [bool; 15]) -> Allow {
        let [
            select_locked,
            select_unlocked,
            format_cells,
            format_columns,
            format_rows,
            insert_columns,
            insert_rows,
            insert_hyperlinks,
            delete_columns,
            delete_rows,
            sort,
            auto_filter,
            pivot_tables,
            objects,
            scenarios,
        ] = l;
        Allow {
            select_locked,
            select_unlocked,
            format_cells,
            format_columns,
            format_rows,
            insert_columns,
            insert_rows,
            insert_hyperlinks,
            delete_columns,
            delete_rows,
            sort,
            auto_filter,
            pivot_tables,
            objects,
            scenarios,
        }
    }
}

/// One of Allow Edit Ranges: cells anyone may change on the protected
/// sheet, or anyone who knows the range's password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditRange {
    pub title: String,
    pub ranges: Vec<Range>,
    pub password: Option<Password>,
    /// Its password has been given since the workbook was opened, so its
    /// cells can be changed until it is closed, as in Excel. Never saved.
    #[serde(skip)]
    pub unlocked: bool,
}

impl EditRange {
    /// Whether its cells can be changed now.
    pub fn open(&self) -> bool {
        self.password.is_none() || self.unlocked
    }

    pub fn contains(&self, c: CellRef) -> bool {
        self.ranges.iter().any(|r| r.contains(c))
    }
}

/// A sheet's protection. `Sheet::protection` is None when the sheet is not
/// protected and has no edit ranges; it stays Some with `on` false when
/// edit ranges are kept on an unprotected sheet, as Excel keeps them.
/// Changed through `Book::edit_meta` (`m.protection`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetProtection {
    /// Whether the sheet is protected.
    pub on: bool,
    pub password: Option<Password>,
    pub allow: Allow,
    /// Allow Edit Ranges.
    pub ranges: Vec<EditRange>,
}

/// Workbook protection, in `BookParts::protection`, changed through
/// `Book::edit_parts`: Protect Workbook (structure, and windows as older
/// Excel offered it), and the password the file is encrypted with.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WorkbookProtection {
    /// Sheets cannot be added, deleted, moved, renamed, hidden or unhidden.
    pub structure: bool,
    pub windows: bool,
    pub password: Option<Password>,
    /// File > Info > Protect Workbook > Encrypt with Password.
    #[serde(skip)]
    pub encrypt: Option<Secret>,
}

impl WorkbookProtection {
    fn is_empty(&self) -> bool {
        !self.structure && !self.windows && self.encrypt.is_none()
    }
}

/// Edit ranges follow inserted and deleted rows and columns; one whose
/// cells are all deleted goes.
impl SheetPart for SheetProtection {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        for e in &mut self.ranges {
            e.ranges = e.ranges.iter().filter_map(|r| shift_range(*r, rows, at, count, insert)).collect();
        }
        self.ranges.retain(|e| !e.ranges.is_empty());
    }
}

/// A range after rows (or columns) are inserted or deleted, None when it is
/// deleted entirely.
fn shift_range(r: Range, rows: bool, at: u32, count: u32, insert: bool) -> Option<Range> {
    let (lo, hi) = if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    let (nlo, nhi) = if insert {
        let mv = |v: u32| if v >= at { (v as u64 + count as u64).min(max as u64 - 1) as u32 } else { v };
        (mv(lo), mv(hi))
    } else {
        let end = at + count;
        if lo >= at && hi < end {
            return None;
        }
        let nlo = if lo < at { lo } else if lo < end { at } else { lo - count };
        let nhi = if hi < at { hi } else if hi < end { at - 1 } else { hi - count };
        (nlo, nhi)
    };
    Some(if rows {
        Range::new(CellRef::new(nlo, r.start.col), CellRef::new(nhi, r.end.col))
    } else {
        Range::new(CellRef::new(r.start.row, nlo), CellRef::new(r.end.row, nhi))
    })
}

// ------------------------------------------------------------- checking

/// An edit, as protection judges it.
#[derive(Clone, Copy, Debug)]
pub enum Act<'a> {
    /// Change what cells hold: typing, clearing contents, pasting, filling,
    /// moving, replacing, Remove Duplicates, Text to Columns. Every cell must
    /// be unlocked or in an open edit range.
    Contents(&'a [Range]),
    /// Format Cells, the Home tab's font, fill, border and number format,
    /// conditional formatting, clearing formats.
    Format,
    /// Column widths, hiding and unhiding columns.
    FormatColumns,
    /// Row heights, hiding and unhiding rows.
    FormatRows,
    InsertColumns,
    InsertRows,
    InsertHyperlinks,
    /// Delete these columns (first, last): allowed only when every cell in
    /// them is unlocked, as in Excel.
    DeleteColumns(u32, u32),
    /// Delete these rows (first, last), likewise.
    DeleteRows(u32, u32),
    /// Sort this range: allowed only when its cells are unlocked, whatever
    /// the permission says, as in Excel.
    Sort(Range),
    /// Use the drop-downs of a filter already on the sheet.
    AutoFilter,
    PivotTables,
    /// Charts, pictures, shapes, notes and comments.
    Objects,
    Scenarios,
    /// What Excel never allows on a protected sheet: merging, data
    /// validation, tables, turning a filter on or off, locking cells.
    Never,
    /// Adding, deleting, moving, renaming, hiding, unhiding or colouring a
    /// sheet's tab, refused while the workbook's structure is protected.
    Structure,
}

/// Whether a sheet is protected now.
pub fn is_protected(book: &Book, sheet: usize) -> bool {
    book.sheets.get(sheet).and_then(|s| s.protection.as_ref()).is_some_and(|p| p.on)
}

/// Whether the workbook's structure is protected.
pub fn structure_locked(book: &Book) -> bool {
    book.parts.protection.as_ref().is_some_and(|p| p.structure)
}

/// Whether `act` may be done on `sheet`, and Excel's message when not.
pub fn check(book: &Book, sheet: usize, act: Act) -> Result<(), String> {
    if let Act::Structure = act {
        return if structure_locked(book) { Err(STRUCTURE.into()) } else { Ok(()) };
    }
    let Some(p) = book.sheets.get(sheet).and_then(|s| s.protection.as_ref()).filter(|p| p.on) else { return Ok(()) };
    let a = &p.allow;
    let all_unlocked = |rs: &[Range]| rs.iter().all(|r| first_locked(book, sheet, *r).is_none());
    let ok = match act {
        Act::Contents(rs) => all_unlocked(rs),
        Act::Format => a.format_cells,
        Act::FormatColumns => a.format_columns,
        Act::FormatRows => a.format_rows,
        Act::InsertColumns => a.insert_columns,
        Act::InsertRows => a.insert_rows,
        Act::InsertHyperlinks => a.insert_hyperlinks,
        Act::DeleteColumns(first, last) => a.delete_columns && all_unlocked(&[Range::cols_span(first, last)]),
        Act::DeleteRows(first, last) => a.delete_rows && all_unlocked(&[Range::rows_span(first, last)]),
        Act::Sort(r) => a.sort && all_unlocked(&[r]),
        Act::AutoFilter => a.auto_filter,
        Act::PivotTables => a.pivot_tables,
        Act::Objects => a.objects,
        Act::Scenarios => a.scenarios,
        Act::Never => false,
        Act::Structure => true,
    };
    if ok { Ok(()) } else { Err(PROTECTED.into()) }
}

thread_local! {
    /// The last edit [`refuse`] turned away, for the interface to say why.
    static REFUSED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// [`check`] for an edit that has no way to say why it did nothing: true
/// when it is refused, with the reason kept for [`take_refusal`].
pub fn refuse(book: &Book, sheet: usize, act: Act) -> bool {
    match check(book, sheet, act) {
        Ok(()) => false,
        Err(why) => {
            REFUSED.with(|r| *r.borrow_mut() = Some(why));
            true
        }
    }
}

/// Why the last refused edit was refused, once.
pub fn take_refusal() -> Option<String> {
    REFUSED.with(|r| r.borrow_mut().take())
}

/// Refuse typing into a locked cell of a protected sheet, with the message
/// Excel gives.
pub fn check_edit(book: &Book, sheet: usize, c: CellRef) -> Result<(), String> {
    check(book, sheet, Act::Contents(&[Range::cell(c)]))
}

/// The edit range whose password would let `c` be changed: Some when `c` is
/// locked on a protected sheet and inside a range still waiting for its
/// password, so the interface can ask for it as Excel does.
pub fn locked_range_at(book: &Book, sheet: usize, c: CellRef) -> Option<usize> {
    let p = book.sheets.get(sheet)?.protection.as_ref().filter(|p| p.on)?;
    if check_edit(book, sheet, c).is_ok() {
        return None;
    }
    p.ranges.iter().position(|e| !e.open() && e.contains(c))
}

/// Whether the cell can be selected: a protected sheet may forbid selecting
/// locked cells, or every cell.
pub fn can_select(book: &Book, sheet: usize, c: CellRef) -> bool {
    let Some(p) = book.sheets.get(sheet).and_then(|s| s.protection.as_ref()).filter(|p| p.on) else { return true };
    if !p.allow.select_unlocked {
        return false;
    }
    p.allow.select_locked || first_locked(book, sheet, Range::cell(c)).is_none()
}

/// Whether the formula bar must not show the cell's formula: Hidden in
/// Format Cells > Protection, on a protected sheet.
pub fn formula_hidden(book: &Book, sheet: usize, c: CellRef) -> bool {
    is_protected(book, sheet) && book.style_at(sheet, c).hidden
}

/// The first cell of `r` that cannot be changed, or None. Blank cells take
/// their row's style, else their column's. A range too big to visit cell by
/// cell is judged by those styles alone, without its edit ranges, so it may
/// be refused when Excel would allow it, never the other way round.
fn first_locked(book: &Book, sheet: usize, r: Range) -> Option<CellRef> {
    let s = &book.sheets[sheet];
    let p = s.protection.as_ref().filter(|p| p.on)?;
    let locked = |id: StyleId| !book.styles.get(id).unlocked;
    let open = |c: CellRef| p.ranges.iter().any(|e| e.open() && e.contains(c));
    if let Some((c, _)) = s.cells_in_columns(r).find(|(c, cell)| locked(cell.style) && !open(*c)) {
        return Some(c);
    }
    let area = r.rows() as u64 * r.cols() as u64;
    if area <= SCAN_LIMIT {
        for col in r.start.col..=r.end.col {
            for row in r.start.row..=r.end.row {
                let c = CellRef::new(row, col);
                if s.get(c).is_none() && locked(s.style_id_at(c)) && !open(c) {
                    return Some(c);
                }
            }
        }
        return None;
    }
    if let Some((&row, _)) = s.row_styles.range(r.start.row..=r.end.row).find(|(_, id)| locked(**id)) {
        return Some(CellRef::new(row, r.start.col));
    }
    let row = (r.start.row..=r.end.row).find(|row| !s.row_styles.contains_key(row))?;
    (r.start.col..=r.end.col).find(|col| locked(s.col_styles.get(col).copied().unwrap_or_default())).map(|col| CellRef::new(row, col))
}

// --------------------------------------------------------------- edits

impl Book {
    /// Protect Sheet: protect `sheet` with `allow`, with `password` when it
    /// is not empty. One undo step; the sheet's edit ranges stay.
    pub fn protect_sheet(&mut self, sheet: usize, password: &str, allow: Allow) -> Result<(), String> {
        let password = if password.is_empty() { None } else { Some(Password::new(password)?) };
        self.edit_meta(sheet, |m| {
            let p = m.protection.get_or_insert_with(SheetProtection::default);
            p.on = true;
            p.password = password;
            p.allow = allow;
        });
        Ok(())
    }

    /// Unprotect Sheet, when `password` is the sheet's (anything does for a
    /// sheet protected without one).
    pub fn unprotect_sheet(&mut self, sheet: usize, password: &str) -> Result<(), String> {
        let Some(p) = self.sheets.get(sheet).and_then(|s| s.protection.as_ref()).filter(|p| p.on) else { return Ok(()) };
        if p.password.as_ref().is_some_and(|h| !h.verify(password)) {
            return Err(WRONG_PASSWORD.into());
        }
        self.edit_meta(sheet, |m| {
            if let Some(p) = m.protection.as_mut() {
                p.on = false;
                p.password = None;
            }
            if m.protection.as_ref().is_some_and(|p| p.ranges.is_empty()) {
                m.protection = None;
            }
        });
        Ok(())
    }

    /// Allow Edit Ranges: replace the sheet's edit ranges, as one undo step.
    /// Refused while the sheet is protected, as Excel greys the command out.
    pub fn set_edit_ranges(&mut self, sheet: usize, ranges: Vec<EditRange>) -> Result<(), String> {
        if is_protected(self, sheet) {
            return Err(PROTECTED.into());
        }
        self.edit_meta(sheet, |m| {
            if ranges.is_empty() {
                if m.protection.as_ref().is_some_and(|p| !p.on) {
                    m.protection = None;
                }
            } else {
                m.protection.get_or_insert_with(SheetProtection::default).ranges = ranges;
            }
        });
        Ok(())
    }

    /// Give an edit range its password, which opens its cells until the
    /// workbook is closed. Not an edit, so not undone.
    pub fn unlock_edit_range(&mut self, sheet: usize, index: usize, password: &str) -> Result<(), String> {
        let range = self
            .sheets
            .get_mut(sheet)
            .and_then(|s| s.protection.as_mut())
            .and_then(|p| p.ranges.get_mut(index))
            .ok_or("There is no such range.")?;
        if range.password.as_ref().is_some_and(|h| !h.verify(password)) {
            return Err(WRONG_PASSWORD.into());
        }
        range.unlocked = true;
        Ok(())
    }

    /// Protect Workbook: protect the structure (and windows), with
    /// `password` when it is not empty. One undo step.
    pub fn protect_workbook(&mut self, password: &str, structure: bool, windows: bool) -> Result<(), String> {
        let password = if password.is_empty() { None } else { Some(Password::new(password)?) };
        self.edit_parts(|parts| {
            let p = parts.protection.get_or_insert_with(WorkbookProtection::default);
            p.structure = structure;
            p.windows = windows;
            p.password = password;
            if p.is_empty() {
                parts.protection = None;
            }
        });
        Ok(())
    }

    /// Unprotect Workbook, when `password` is the workbook's.
    pub fn unprotect_workbook(&mut self, password: &str) -> Result<(), String> {
        let Some(p) = self.parts.protection.as_ref() else { return Ok(()) };
        if p.password.as_ref().is_some_and(|h| !h.verify(password)) {
            return Err(WRONG_PASSWORD.into());
        }
        self.edit_parts(|parts| {
            if let Some(p) = parts.protection.as_mut() {
                p.structure = false;
                p.windows = false;
                p.password = None;
                if p.is_empty() {
                    parts.protection = None;
                }
            }
        });
        Ok(())
    }

    /// Whether the workbook's structure or windows are protected.
    pub fn workbook_protected(&self) -> bool {
        self.parts.protection.as_ref().is_some_and(|p| p.structure || p.windows)
    }

    /// Encrypt with Password: the password the file is encrypted with when
    /// saved as .xlsx, or None (or an empty one) to save it unencrypted.
    pub fn set_encryption(&mut self, password: Option<&str>) {
        let secret = password.filter(|p| !p.is_empty()).map(|p| Secret(p.to_string()));
        self.edit_parts(|parts| {
            parts.protection.get_or_insert_with(WorkbookProtection::default).encrypt = secret;
            if parts.protection.as_ref().is_some_and(WorkbookProtection::is_empty) {
                parts.protection = None;
            }
        });
    }

    /// Whether saving encrypts the file.
    pub fn encrypted(&self) -> bool {
        self.parts.protection.as_ref().is_some_and(|p| p.encrypt.is_some())
    }

    /// A workbook just opened with `password`: saving encrypts it again with
    /// the same one. Not an edit.
    pub fn opened_with_password(&mut self, password: &str) {
        self.parts.protection.get_or_insert_with(WorkbookProtection::default).encrypt = Some(Secret(password.to_string()));
    }
}

// ----------------------------------------------------------- encryption

/// Whether a file's bytes are an encrypted Office package rather than a zip.
pub fn is_encrypted(bytes: &[u8]) -> bool {
    crypt::is_encrypted(bytes)
}

/// The .xlsx zip inside an encrypted file.
pub fn decrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>, String> {
    crypt::decrypt(bytes, password).map_err(|e| match e {
        crypt::CryptError::WrongPassword => WRONG_PASSWORD.to_string(),
        other => other.to_string(),
    })
}

/// The bytes to write for an .xlsx: `package` itself, or encrypted when the
/// workbook has a password to open (ECMA-376 Agile, AES-256, SHA-512).
pub fn seal(book: &Book, package: Vec<u8>) -> Result<Vec<u8>, String> {
    match book.parts.protection.as_ref().and_then(|p| p.encrypt.as_ref()) {
        Some(Secret(password)) => crypt::encrypt(&package, password).map_err(|e| format!("Could not encrypt the workbook: {e}")),
        None => Ok(package),
    }
}

// ----------------------------------------------------------------- xlsx

/// Where an element starts and ends in a part, by its unprefixed name.
pub(crate) fn span(xml: &str, name: &str) -> Option<(usize, usize)> {
    let open = format!("<{name}");
    let mut from = 0;
    let a = loop {
        let at = from + xml[from..].find(&open)?;
        if matches!(xml.as_bytes().get(at + open.len()), Some(b' ' | b'/' | b'>' | b'\t' | b'\r' | b'\n')) {
            break at;
        }
        from = at + open.len();
    };
    let head = a + xml[a..].find('>')?;
    if xml.as_bytes()[head - 1] == b'/' {
        return Some((a, head + 1));
    }
    let close = format!("</{name}>");
    let b = head + xml[head..].find(&close)? + close.len();
    Some((a, b))
}

/// The element called `name`, parsed, when the part has one.
pub(crate) fn element(xml: &str, name: &str) -> Option<Node> {
    let (a, b) = span(xml, name)?;
    tree(&xml[a..b]).ok()
}

/// An attribute name with `prefix` before it: `workbook` makes
/// `algorithmName` into `workbookAlgorithmName`.
fn prefixed(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}{}{}", name[..1].to_uppercase(), &name[1..]) }
}

/// A password from an element's attributes, with `prefix` before the
/// modern names and `legacy` the name of the old hash.
fn read_password(n: &Node, prefix: &str, legacy: &str) -> Option<Password> {
    let get = |k: &str| n.attr(&prefixed(prefix, k));
    if let (Some(algorithm), Some(hash), Some(salt)) = (get("algorithmName"), get("hashValue"), get("saltValue")) {
        let spins = n.attrs.num(&prefixed(prefix, "spinCount")).unwrap_or(0);
        return Some(Password::Hashed { algorithm: algorithm.into(), hash: hash.into(), salt: salt.into(), spins });
    }
    n.attr(legacy).and_then(|h| u16::from_str_radix(h.trim(), 16).ok()).filter(|h| *h != 0).map(Password::Legacy)
}

/// A password as attributes, the same way round.
fn write_password(p: &Password, prefix: &str, legacy: &str) -> String {
    match p {
        Password::Legacy(h) => format!(" {legacy}=\"{h:04X}\""),
        Password::Hashed { algorithm, hash, salt, spins } => format!(
            " {}=\"{}\" {}=\"{}\" {}=\"{}\" {}=\"{spins}\"",
            prefixed(prefix, "algorithmName"),
            esc(algorithm),
            prefixed(prefix, "hashValue"),
            esc(hash),
            prefixed(prefix, "saltValue"),
            esc(salt),
            prefixed(prefix, "spinCount"),
        ),
    }
}

/// Read `<sheetProtection>` and `<protectedRanges>`.
pub(crate) fn read_xlsx(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let mut p = SheetProtection::default();
    if let Some(n) = element(src.xml, "sheetProtection") {
        p.on = n.attrs.flag("sheet") == Some(true);
        p.password = read_password(&n, "", "password");
        let mut list = [false; 15];
        for (slot, (_, attr, default)) in list.iter_mut().zip(PERMISSIONS) {
            // The attributes say what is protected; the list, what is allowed.
            *slot = !n.attrs.flag(attr).unwrap_or(default);
        }
        p.allow = Allow::from_list(list);
    }
    if let Some(n) = element(src.xml, "protectedRanges") {
        for r in n.all("protectedRange") {
            let ranges: Vec<Range> = r.attr("sqref").unwrap_or_default().split_whitespace().filter_map(Range::parse).collect();
            if ranges.is_empty() {
                continue;
            }
            let title = r.attr("name").unwrap_or("Range").to_string();
            p.ranges.push(EditRange { title, ranges, password: read_password(r, "", "password"), unlocked: false });
        }
    }
    if p.on || !p.ranges.is_empty() {
        sheet.protection = Some(p);
    }
    Ok(())
}

/// Read `<workbookProtection>` from the workbook part.
pub(crate) fn read_workbook(src: &mut BookSource, parts: &mut BookParts) -> Result<(), String> {
    let Some(xml) = src.part("xl/workbook.xml") else { return Ok(()) };
    let Some(n) = element(&xml, "workbookProtection") else { return Ok(()) };
    let p = WorkbookProtection {
        structure: n.attrs.flag("lockStructure") == Some(true),
        windows: n.attrs.flag("lockWindows") == Some(true),
        password: read_password(&n, "workbook", "workbookPassword"),
        encrypt: None,
    };
    if p.structure || p.windows {
        parts.protection = Some(p);
    }
    Ok(())
}

/// Nothing is written here: rust_xlsxwriter writes only the old 16-bit
/// hash, so [`patch_xlsx`] writes protection into the finished archive.
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut Worksheet) -> Result<(), XlsxError> {
    Ok(())
}

/// Whether any protection has to be added to the finished archive.
pub(crate) fn wants_patch(book: &Book) -> bool {
    book.workbook_protected() || book.sheets.iter().any(|s| s.protection.is_some())
}

/// `<sheetProtection>` and `<protectedRanges>` for a sheet.
fn sheet_xml(p: &SheetProtection) -> String {
    let mut out = String::new();
    if p.on {
        out.push_str("<sheetProtection");
        if let Some(pw) = &p.password {
            out.push_str(&write_password(pw, "", "password"));
        }
        out.push_str(" sheet=\"1\"");
        for (allowed, (_, attr, default)) in p.allow.list().into_iter().zip(PERMISSIONS) {
            let protected = !allowed;
            if protected != default {
                out.push_str(&format!(" {attr}=\"{}\"", u8::from(protected)));
            }
        }
        out.push_str("/>");
    }
    if !p.ranges.is_empty() {
        out.push_str("<protectedRanges>");
        for r in &p.ranges {
            let sqref: Vec<String> = r.ranges.iter().map(Range::a1).collect();
            out.push_str(&format!("<protectedRange name=\"{}\" sqref=\"{}\"", esc(&r.title), sqref.join(" ")));
            if let Some(pw) = &r.password {
                out.push_str(&write_password(pw, "", "password"));
            }
            out.push_str("/>");
        }
        out.push_str("</protectedRanges>");
    }
    out
}

/// Add sheet protection, edit ranges and `<workbookProtection>` to the
/// finished archive, where the schema puts them: after the sheet's data,
/// and before the workbook's views.
pub(crate) fn patch_xlsx(book: &Book, files: &mut [(String, Vec<u8>)]) -> Result<(), String> {
    for (i, sheet) in book.sheets.iter().enumerate() {
        let Some(p) = &sheet.protection else { continue };
        let name = format!("xl/worksheets/sheet{}.xml", i + 1);
        let Some(part) = files.iter_mut().find(|(n, _)| *n == name) else { continue };
        let xml = String::from_utf8_lossy(&part.1).into_owned();
        let Some((_, at)) = span(&xml, "sheetData") else { continue };
        let at = span(&xml[at..], "sheetCalcPr").filter(|(a, _)| xml[at..at + a].trim().is_empty()).map_or(at, |(_, b)| at + b);
        part.1 = format!("{}{}{}", &xml[..at], sheet_xml(p), &xml[at..]).into_bytes();
    }
    if let Some(p) = book.parts.protection.as_ref().filter(|p| p.structure || p.windows)
        && let Some(part) = files.iter_mut().find(|(n, _)| n == "xl/workbook.xml")
    {
        let xml = String::from_utf8_lossy(&part.1).into_owned();
        let at = span(&xml, "bookViews").or_else(|| span(&xml, "sheets")).map(|(a, _)| a).ok_or("The workbook part has no sheets.")?;
        let mut e = String::from("<workbookProtection");
        if let Some(pw) = &p.password {
            e.push_str(&write_password(pw, "workbook", "workbookPassword"));
        }
        if p.structure {
            e.push_str(" lockStructure=\"1\"");
        }
        if p.windows {
            e.push_str(" lockWindows=\"1\"");
        }
        e.push_str("/>");
        part.1 = format!("{}{e}{}", &xml[..at], &xml[at..]).into_bytes();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Excel's own 16-bit hashes, as rust_xlsxwriter's tests record them.
    #[test]
    fn legacy_hash_matches_excel() {
        for (pw, want) in [
            ("", "0000"),
            ("password", "83AF"),
            ("This is a longer phrase", "D14E"),
            ("0", "CE2A"),
            ("01", "CEED"),
            ("0123456789", "FF84"),
            ("012345678901234", "EFA5"),
        ] {
            assert_eq!(format!("{:04X}", legacy_hash(pw)), want, "{pw}");
        }
        assert!(Password::Legacy(0x83AF).verify("password"));
        assert!(!Password::Legacy(0x83AF).verify("Password"));
    }

    /// Known answers for the SHA-512 hash Excel writes. The expected values
    /// were computed with Python's `hashlib` by a separate script written
    /// from MS-OFFCRYPTO 2.4.2.4, not from this code: salt 00..0f.
    #[test]
    fn sha512_hash_matches_an_independent_derivation() {
        let salt: Vec<u8> = (0u8..16).collect();
        let Password::Hashed { algorithm, hash, salt: s, spins } = Password::with_salt("password", &salt, 100_000) else {
            panic!("hashed")
        };
        assert_eq!((algorithm.as_str(), s.as_str(), spins), ("SHA-512", "AAECAwQFBgcICQoLDA0ODw==", 100_000));
        assert_eq!(hash, "x01qKaF9y9cQwPxHrE46zKhOLAHXLgmWjpZRPwqjkl6tpT1Lq9JXlHzPvHxsy/q0gWkWsUumW+mgF2sVqd4VXQ==");
        let Password::Hashed { hash, .. } = Password::with_salt("Pässwörd", &salt, 1000) else { panic!("hashed") };
        assert_eq!(hash, "YsJI0DmcfNjzDGwrWfBAbYz1y/wnRjTEGce827Q76MdEl3hLlUHzVeBW1ion/i7klKbYUKgp9WzB0A8LIQ4A0w==");
        let other = |algorithm: &str, hash: &str| Password::Hashed {
            algorithm: algorithm.into(),
            hash: hash.into(),
            salt: "AAECAwQFBgcICQoLDA0ODw==".into(),
            spins: 10,
        };
        assert!(other("SHA-256", "d3r66jDa5WptWucGfbzvHzqIn0FM4NL593LeoB228QE=").verify("abc"));
        assert!(other("SHA-1", "ZZbPMR9M3oQkkuCnRUI3qhb/dP8=").verify("abc"));
        assert!(!other("MD2", "ZZbPMR9M3oQkkuCnRUI3qhb/dP8=").verify("abc"));
    }

    #[test]
    fn a_new_password_verifies_and_is_salted() {
        let a = Password::new("secret").expect("hashes");
        let b = Password::new("secret").expect("hashes");
        assert!(a.verify("secret") && !a.verify("Secret") && !a.verify(""));
        assert_ne!(a, b, "a fresh salt each time");
        let huge = Password::Hashed { algorithm: "SHA-512".into(), hash: String::new(), salt: String::new(), spins: u32::MAX };
        assert!(!huge.verify("x"), "too many spins is refused, not computed");
    }

    fn c(a1: &str) -> CellRef {
        CellRef::parse(a1).expect("a cell")
    }

    fn r(a1: &str) -> Range {
        Range::parse(a1).expect("a range")
    }

    /// A sheet with B2 unlocked, protected with `allow`.
    fn protected(allow: Allow) -> Book {
        let mut b = Book::new();
        b.set_input(0, c("A1"), "1").expect("types");
        b.apply_style(0, &[r("B2")], &|s| s.unlocked = true);
        b.protect_sheet(0, "", allow).expect("protects");
        b
    }

    #[test]
    fn typing_is_refused_in_locked_cells_only() {
        let mut b = protected(Allow::default());
        assert_eq!(b.set_input(0, c("A1"), "2"), Err(PROTECTED.to_string()));
        assert_eq!(b.set_input(0, c("Z99"), "2"), Err(PROTECTED.to_string()));
        b.set_input(0, c("B2"), "2").expect("unlocked cells take typing");
        assert!(check(&b, 0, Act::Contents(&[r("B2")])).is_ok());
        assert!(check(&b, 0, Act::Contents(&[r("B2:B3")])).is_err());
        assert!(check(&b, 0, Act::Contents(&[r("A:A")])).is_err(), "whole columns are judged by their styles");
        b.unprotect_sheet(0, "").expect("no password");
        b.set_input(0, c("A1"), "2").expect("unprotected");
    }

    /// Each permission lets through its own action and nothing else.
    #[test]
    fn each_permission_allows_its_own_action() {
        let actions: [(usize, Act); 13] = [
            (2, Act::Format),
            (3, Act::FormatColumns),
            (4, Act::FormatRows),
            (5, Act::InsertColumns),
            (6, Act::InsertRows),
            (7, Act::InsertHyperlinks),
            (8, Act::DeleteColumns(5, 5)),
            (9, Act::DeleteRows(5, 5)),
            (10, Act::Sort(Range::cell(CellRef::new(1, 1)))),
            (11, Act::AutoFilter),
            (12, Act::PivotTables),
            (13, Act::Objects),
            (14, Act::Scenarios),
        ];
        let none = protected(Allow::default());
        for (_, act) in actions {
            assert_eq!(check(&none, 0, act), Err(PROTECTED.to_string()), "{act:?}");
        }
        for (i, act) in actions {
            let mut list = Allow::default().list();
            list[i] = true;
            let mut b = protected(Allow::from_list(list));
            // Unlock row 6 and column F, so deleting them is up to the
            // permission alone.
            b.unprotect_sheet(0, "").expect("no password");
            b.apply_style(0, &[Range::rows_span(5, 5), Range::cols_span(5, 5)], &|s| s.unlocked = true);
            b.protect_sheet(0, "", Allow::from_list(list)).expect("protects");
            for (j, other) in actions {
                assert_eq!(check(&b, 0, other).is_ok(), i == j, "{act:?} allowed, {other:?} asked");
            }
        }
        let all = protected(Allow::from_list([true; 15]));
        assert!(check(&all, 0, Act::Never).is_err());
        assert!(check(&all, 0, Act::Sort(r("A1:B2"))).is_err(), "a sort over locked cells is refused anyway");
        assert!(check(&all, 0, Act::DeleteRows(0, 0)).is_err(), "row 1 holds locked cells");
        assert!(check(&all, 0, Act::DeleteColumns(0, 0)).is_err(), "so does column A");
        assert!(check(&all, 0, Act::Structure).is_ok(), "the workbook is not protected");
    }

    #[test]
    fn selection_permissions() {
        let mut list = Allow::default().list();
        list[0] = false;
        let b = protected(Allow::from_list(list));
        assert!(can_select(&b, 0, c("B2")) && !can_select(&b, 0, c("A1")));
        let b = protected(Allow::from_list([false; 15]));
        assert!(!can_select(&b, 0, c("B2")));
        assert!(can_select(&Book::new(), 0, c("A1")));
    }

    #[test]
    fn hidden_formulas_are_hidden_only_while_protected() {
        let mut b = Book::new();
        b.set_input(0, c("A1"), "=1+1").expect("types");
        b.apply_style(0, &[r("A1")], &|s| s.hidden = true);
        assert!(!formula_hidden(&b, 0, c("A1")));
        b.protect_sheet(0, "pw", Allow::default()).expect("protects");
        assert!(formula_hidden(&b, 0, c("A1")) && !formula_hidden(&b, 0, c("A2")));
    }

    #[test]
    fn passwords_guard_unprotecting() {
        let mut b = protected(Allow::default());
        b.unprotect_sheet(0, "").expect("no password");
        b.protect_sheet(0, "pw", Allow::default()).expect("protects");
        assert_eq!(b.unprotect_sheet(0, "PW"), Err(WRONG_PASSWORD.to_string()));
        assert!(is_protected(&b, 0));
        b.unprotect_sheet(0, "pw").expect("right password");
        assert!(b.sheet(0).protection.is_none());
        assert!(b.undo(), "unprotecting is one undo step");
        assert!(is_protected(&b, 0));
    }

    #[test]
    fn edit_ranges_open_with_or_without_a_password() {
        let mut b = Book::new();
        let ranges = vec![
            EditRange { title: "Open".into(), ranges: vec![r("A1:A3")], password: None, unlocked: false },
            EditRange { title: "Keyed".into(), ranges: vec![r("C1")], password: Some(Password::with_salt("k", b"salt", 10)), unlocked: false },
        ];
        b.set_edit_ranges(0, ranges).expect("unprotected");
        b.protect_sheet(0, "", Allow::default()).expect("protects");
        b.set_input(0, c("A2"), "x").expect("an open range takes typing");
        assert!(b.set_input(0, c("C1"), "x").is_err());
        assert_eq!(locked_range_at(&b, 0, c("C1")), Some(1));
        assert_eq!(locked_range_at(&b, 0, c("D1")), None);
        assert_eq!(b.unlock_edit_range(0, 1, "K"), Err(WRONG_PASSWORD.to_string()));
        b.unlock_edit_range(0, 1, "k").expect("right password");
        b.set_input(0, c("C1"), "x").expect("unlocked for the session");
        assert!(b.set_edit_ranges(0, Vec::new()).is_err(), "not while protected");
    }

    #[test]
    fn edit_ranges_follow_inserted_rows() {
        let mut p = SheetProtection {
            ranges: vec![EditRange { title: "R".into(), ranges: vec![r("B2:B3")], password: None, unlocked: false }],
            ..SheetProtection::default()
        };
        p.shift(true, 0, 2, true);
        assert_eq!(p.ranges[0].ranges, vec![r("B4:B5")]);
        p.shift(true, 3, 2, false);
        assert!(p.ranges.is_empty(), "a range whose rows are all deleted goes");
    }

    #[test]
    fn workbook_structure_protection() {
        let mut b = Book::new();
        assert!(check(&b, 0, Act::Structure).is_ok());
        b.protect_workbook("pw", true, false).expect("protects");
        assert_eq!(check(&b, 0, Act::Structure), Err(STRUCTURE.to_string()));
        assert!(refuse(&b, 0, Act::Structure));
        assert_eq!(take_refusal().as_deref(), Some(STRUCTURE));
        assert_eq!(take_refusal(), None);
        assert_eq!(b.unprotect_workbook("x"), Err(WRONG_PASSWORD.to_string()));
        b.unprotect_workbook("pw").expect("right password");
        assert!(b.parts().protection.is_none());
    }

    /// A file name of its own for each test, since they run side by side.
    fn scratch(what: &str) -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!("aos-protect-{what}-{}-{n}.xlsx", std::process::id()))
    }

    /// The book saved and opened again, with its first sheet's part and the
    /// workbook part as written.
    fn round_trip(b: &Book) -> (Book, String, String) {
        let path = scratch("trip");
        crate::io::save(b, &path, crate::FileFormat::Xlsx, 0).expect("saves");
        let file = std::fs::File::open(&path).expect("opens");
        let mut zip = zip::ZipArchive::new(file).expect("a zip");
        let mut part = |name: &str| {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut zip.by_name(name).expect("the part"), &mut s).expect("reads");
            s
        };
        let (sheet, workbook) = (part("xl/worksheets/sheet1.xml"), part("xl/workbook.xml"));
        let back = crate::io::open(&path).expect("reads back");
        let _ = std::fs::remove_file(&path);
        (back, sheet, workbook)
    }

    #[test]
    fn xlsx_round_trip_of_protection() {
        let mut b = Book::new();
        b.set_input(0, c("A1"), "=1+1").expect("types");
        b.apply_style(0, &[r("A1")], &|s| s.hidden = true);
        b.apply_style(0, &[r("B2")], &|s| s.unlocked = true);
        let ranges = vec![
            EditRange { title: "Inputs".into(), ranges: vec![r("D1:D5"), r("F2")], password: None, unlocked: false },
            EditRange { title: "Keyed & <odd>".into(), ranges: vec![r("E1")], password: Some(Password::Legacy(0x83AF)), unlocked: false },
        ];
        b.set_edit_ranges(0, ranges).expect("sets");
        let mut list = Allow::default().list();
        list[0] = false;
        list[2] = true;
        list[11] = true;
        b.protect_sheet(0, "pw", Allow::from_list(list)).expect("protects");
        b.protect_workbook("book", true, false).expect("protects");

        let (back, sheet, workbook) = round_trip(&b);
        assert!(sheet.contains("algorithmName=\"SHA-512\""), "{sheet}");
        assert!(sheet.contains("spinCount=\"100000\""));
        assert!(sheet.contains("formatCells=\"0\"") && sheet.contains("autoFilter=\"0\"") && sheet.contains("selectLockedCells=\"1\""));
        assert!(sheet.contains("objects=\"1\"") && sheet.contains("scenarios=\"1\""));
        assert!(sheet.find("</sheetData>") < sheet.find("<sheetProtection"));
        assert!(sheet.contains("password=\"83AF\""));
        assert!(workbook.contains("workbookAlgorithmName=\"SHA-512\"") && workbook.contains("lockStructure=\"1\""));
        assert!(workbook.find("<workbookProtection") < workbook.find("<bookViews"));

        assert_eq!(back.sheet(0).protection, b.sheet(0).protection);
        assert_eq!(back.parts().protection, b.parts().protection);
        assert!(back.style_at(0, c("A1")).hidden && !back.style_at(0, c("A1")).unlocked);
        assert!(back.style_at(0, c("B2")).unlocked);
        let mut back = back;
        assert!(back.unprotect_sheet(0, "nope").is_err());
        back.unprotect_sheet(0, "pw").expect("the hash survives the trip");
        back.unprotect_workbook("book").expect("the hash survives the trip");
    }

    /// Edit ranges on an unprotected sheet are kept, as Excel keeps them.
    #[test]
    fn edit_ranges_without_protection_round_trip() {
        let mut b = Book::new();
        b.set_edit_ranges(0, vec![EditRange { title: "R".into(), ranges: vec![r("A1")], password: None, unlocked: false }]).expect("sets");
        let (back, sheet, _) = round_trip(&b);
        assert!(!sheet.contains("<sheetProtection") && sheet.contains("<protectedRanges>"));
        assert_eq!(back.sheet(0).protection, b.sheet(0).protection);
    }

    #[test]
    fn an_encrypted_workbook_round_trips() {
        let mut b = Book::new();
        b.set_input(0, c("A1"), "Locked away").expect("types");
        b.set_encryption(Some("open sesame"));
        assert!(b.encrypted());
        let path = scratch("plain");
        crate::io::save(&b, &path, crate::FileFormat::Xlsx, 0).expect("saves");
        let plain = std::fs::read(&path).expect("reads");
        let sealed = seal(&b, plain.clone()).expect("encrypts");
        assert!(is_encrypted(&sealed) && !is_encrypted(&plain));
        assert_eq!(decrypt(&sealed, "wrong"), Err(WRONG_PASSWORD.to_string()));
        let opened = decrypt(&sealed, "open sesame").expect("decrypts");
        std::fs::write(&path, &opened).expect("writes");
        let mut back = crate::io::open(&path).expect("reads");
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.view(0, c("A1")).text, "Locked away");
        assert!(!back.encrypted());
        back.opened_with_password("open sesame");
        assert!(back.encrypted());
        assert!(!format!("{:?}", back.parts().protection).contains("sesame"), "the password is not printed");
        b.set_encryption(None);
        assert!(!b.encrypted() && b.parts().protection.is_none());
        assert_eq!(seal(&b, plain.clone()).expect("plain"), plain);
    }
}
