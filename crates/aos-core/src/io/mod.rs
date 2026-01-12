//! Opening and saving files.
//!
//! | format | read                         | write              |
//! |--------|------------------------------|--------------------|
//! | .xlsx  | own OOXML reader (styles)    | rust_xlsxwriter    |
//! | .xls   | calamine                     | no                 |
//! | .ods   | calamine                     | own minimal writer |
//! | .csv   | own (RFC 4180, sniffing)     | own (shown text)   |
//! | .tsv   | own                          | own                |

mod calamine;
mod csv;
pub mod keep;
pub(crate) mod ods;
pub mod parts;
mod xlsx_read;
mod xlsx_rules;
mod xlsx_write;
pub(crate) mod xml;

pub use keep::dropped_features;

use std::path::Path;

use crate::book::Book;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileFormat {
    Xlsx,
    Xls,
    Ods,
    Csv,
    Tsv,
}

impl FileFormat {
    /// The format a file name's extension says, case-insensitive. Macro and
    /// template variants of the workbook format count as .xlsx.
    pub fn from_path(p: &Path) -> Option<Self> {
        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "xlsx" | "xlsm" | "xltx" | "xltm" => FileFormat::Xlsx,
            "xls" | "xla" => FileFormat::Xls,
            "ods" => FileFormat::Ods,
            "csv" => FileFormat::Csv,
            "tsv" | "tab" => FileFormat::Tsv,
            _ => return None,
        })
    }

    pub fn can_write(self) -> bool {
        !matches!(self, FileFormat::Xls)
    }

    pub fn extension(self) -> &'static str {
        match self {
            FileFormat::Xlsx => "xlsx",
            FileFormat::Xls => "xls",
            FileFormat::Ods => "ods",
            FileFormat::Csv => "csv",
            FileFormat::Tsv => "tsv",
        }
    }
}

/// Open a spreadsheet file of any supported format.
pub fn open(path: &Path) -> Result<Book, String> {
    let fmt = FileFormat::from_path(path).ok_or("This kind of file cannot be opened.")?;
    match fmt {
        FileFormat::Xlsx => xlsx_read::read(path),
        FileFormat::Xls | FileFormat::Ods => calamine::read(path),
        FileFormat::Csv | FileFormat::Tsv => {
            let bytes = std::fs::read(path).map_err(|e| format!("Could not open the file: {e}"))?;
            let text = csv::decode(&bytes);
            let delim = if fmt == FileFormat::Tsv { '\t' } else { csv::sniff(&text) };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Sheet1");
            Ok(csv::read_text(&text, delim, stem))
        }
    }
}

/// Save a book. CSV and TSV hold one sheet, so they save `active_sheet`.
/// The file is written to a temporary name beside the target first and then
/// moved over it, so a failed save never leaves a half-written file.
pub fn save(book: &Book, path: &Path, fmt: FileFormat, active_sheet: usize) -> Result<(), String> {
    let active = active_sheet.min(book.sheets().len().saturating_sub(1));
    let bytes = match fmt {
        FileFormat::Xlsx => xlsx_write::to_bytes(book, active)?,
        FileFormat::Ods => ods::to_bytes(book)?,
        FileFormat::Csv => {
            // A byte order mark, as Excel's "CSV UTF-8" writes, so Excel reads
            // non-ASCII text correctly when the file is opened again.
            let mut b = vec![0xEF, 0xBB, 0xBF];
            b.extend_from_slice(csv::write_text(book, active, ',').as_bytes());
            b
        }
        FileFormat::Tsv => csv::write_text(book, active, '\t').into_bytes(),
        FileFormat::Xls => return Err("Saving in the old .xls format is not supported; save as .xlsx instead.".into()),
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("book");
    let tmp = path.with_file_name(format!(".{name}.saving"));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Could not save the file: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not save the file: {e}")
    })
}
