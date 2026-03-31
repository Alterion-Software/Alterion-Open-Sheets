//! The hooks through which each work package reads and writes its own part
//! of an .xlsx, so none of them has to edit the reader or the writer.
//!
//! Owned by the lead. The reader (`xlsx_read`) calls [`read_sheet`] once per
//! worksheet after reading its cells, and [`read_book`] once at the end; the
//! writer (`xlsx_write`) calls [`write_sheet`] once per worksheet after
//! writing its cells, and [`finish`] on the finished archive, for what
//! rust_xlsxwriter cannot write (the 1904 date flag, pivot tables, workbook
//! protection, kept parts).
//!
//! Each hook reparses only the XML it wants. A worksheet's own part is
//! handed over whole; `part` reads any other part of the archive.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use rust_xlsxwriter::{Worksheet, XlsxError};

use super::xml::tree;
use crate::book::Book;
use crate::sheet::Sheet;

/// One worksheet part being read, for the hooks.
pub struct SheetSource<'a> {
    /// The worksheet part's XML.
    pub xml: &'a str,
    /// Its name in the archive, such as `xl/worksheets/sheet1.xml`.
    pub path: &'a str,
    read: &'a mut dyn FnMut(&str) -> Option<String>,
}

impl<'a> SheetSource<'a> {
    pub(crate) fn new(xml: &'a str, path: &'a str, read: &'a mut dyn FnMut(&str) -> Option<String>) -> Self {
        SheetSource { xml, path, read }
    }

    /// Any part of the archive by name, such as `xl/styles.xml`.
    pub fn part(&mut self, name: &str) -> Option<String> {
        (self.read)(name)
    }

    /// The worksheet's relationships: id to (type, part name), with relative
    /// targets resolved against the worksheet's folder.
    pub fn rels(&mut self) -> HashMap<String, (String, String)> {
        let (dir, file) = self.path.rsplit_once('/').unwrap_or(("", self.path));
        let Some(xml) = self.part(&format!("{dir}/_rels/{file}.rels")) else { return HashMap::new() };
        let Ok(root) = tree(&xml) else { return HashMap::new() };
        root.all("Relationship")
            .filter_map(|r| {
                let kind = r.attr("Type").unwrap_or_default().rsplit('/').next().unwrap_or_default().to_string();
                Some((r.attr("Id")?.to_string(), (kind, resolve(dir, r.attr("Target")?))))
            })
            .collect()
    }
}

/// The workbook being read, for the hooks that read workbook-wide parts.
pub struct BookSource<'a> {
    /// Every part name in the archive.
    pub names: &'a [String],
    read: &'a mut dyn FnMut(&str) -> Option<String>,
}

impl<'a> BookSource<'a> {
    pub(crate) fn new(names: &'a [String], read: &'a mut dyn FnMut(&str) -> Option<String>) -> Self {
        BookSource { names, read }
    }

    /// Any part of the archive by name.
    pub fn part(&mut self, name: &str) -> Option<String> {
        (self.read)(name)
    }
}

/// A relationship target as a part name: absolute targets lose their `/`,
/// relative ones are taken from `dir` with `..` followed.
pub fn resolve(dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for piece in target.split('/') {
        match piece {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Every work package's reader for one worksheet, after its cells.
pub(crate) fn read_sheet(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    super::xlsx_rules::read(src, sheet)?; // WP1
    crate::data::read_xlsx(src, sheet)?; // WP2
    crate::chart::xlsx::read(src, sheet)?; // WP3
    crate::pivot::read_xlsx(src, sheet)?; // WP4
    crate::table::read_xlsx(src, sheet)?; // WP6
    crate::notes::read_xlsx(src, sheet)?; // WP7
    crate::print::read_xlsx(src, sheet)?; // WP8
    crate::protect::read_xlsx(src, sheet)?; // WP9
    super::keep::read_sheet(src, sheet)?; // WP11
    Ok(())
}

/// Every work package's reader for the workbook, after the sheets and names.
pub(crate) fn read_book(src: &mut BookSource, book: &mut Book) -> Result<(), String> {
    crate::pivot::read_caches(src, &mut book.parts)?; // WP4
    crate::protect::read_workbook(src, &mut book.parts)?; // WP9
    super::keep::read_book(src, book)?; // WP11
    Ok(())
}

/// Every work package's writer for one worksheet, after its cells.
pub(crate) fn write_sheet(sheet: &Sheet, ws: &mut Worksheet) -> Result<(), XlsxError> {
    super::xlsx_rules::write(sheet, ws)?; // WP1
    crate::data::write_xlsx(sheet, ws)?; // WP2
    crate::chart::xlsx::write(sheet, ws)?; // WP3
    crate::pivot::write_xlsx(sheet, ws)?; // WP4
    crate::table::write_xlsx(sheet, ws)?; // WP6
    crate::notes::write_xlsx(sheet, ws)?; // WP7
    crate::print::write_xlsx(sheet, ws)?; // WP8
    crate::protect::write_xlsx(sheet, ws)?; // WP9
    Ok(())
}

/// The archive rust_xlsxwriter produced, with what it cannot write added.
/// Left byte for byte as it is when nothing needs adding.
pub(crate) fn finish(book: &Book, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let date1904 = book.date1904();
    let wanted = date1904
        || crate::pivot::wants_patch(book)
        || crate::notes::wants_patch(book)
        || crate::protect::wants_patch(book)
        || super::keep::wants_patch(book);
    if !wanted {
        return Ok(bytes);
    }
    let mut files = unpack(&bytes)?;
    if date1904 {
        set_date1904(&mut files);
    }
    crate::pivot::patch_xlsx(book, &mut files)?; // WP4
    crate::notes::patch_xlsx(book, &mut files)?; // WP7
    crate::protect::patch_xlsx(book, &mut files)?; // WP9
    super::keep::patch_xlsx(book, &mut files)?; // WP11
    pack(files)
}

fn zip_error(e: zip::result::ZipError) -> String {
    format!("Could not write the .xlsx file: {e}")
}

fn unpack(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut files = Vec::with_capacity(src.len());
    for i in 0..src.len() {
        let mut f = src.by_index(i).map_err(zip_error)?;
        let name = f.name().map_err(zip_error)?.to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).map_err(|e| e.to_string())?;
        files.push((name, data));
    }
    Ok(files)
}

fn pack(files: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        out.start_file(name, opts).map_err(zip_error)?;
        out.write_all(&data).map_err(|e| e.to_string())?;
    }
    Ok(out.finish().map_err(zip_error)?.into_inner())
}

/// rust_xlsxwriter has no switch for the 1904 date system, so the workbook
/// part is given date1904="1" here.
fn set_date1904(files: &mut [(String, Vec<u8>)]) {
    for (name, data) in files.iter_mut() {
        if name == "xl/workbook.xml" {
            let xml = String::from_utf8_lossy(data);
            let patched = if xml.contains("<workbookPr") {
                xml.replacen("<workbookPr", "<workbookPr date1904=\"1\"", 1)
            } else {
                xml.replacen("<bookViews", "<workbookPr date1904=\"1\"/><bookViews", 1)
            };
            *data = patched.into_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relationship_targets_resolve_against_the_folder() {
        assert_eq!(resolve("xl/worksheets", "../tables/table1.xml"), "xl/tables/table1.xml");
        assert_eq!(resolve("xl/worksheets", "/xl/comments1.xml"), "xl/comments1.xml");
        assert_eq!(resolve("xl", "./worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
    }
}
