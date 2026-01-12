//! File fidelity: what an .xlsx holds that this application does not model,
//! kept and written back, and the warning the Info page gives about what
//! saving would lose.
//!
//! Reading: [`read_sheet`] runs after every work package's own reader and
//! keeps each worksheet element that nothing claimed, with the
//! relationships it uses; [`read_book`] does the same for the workbook part
//! and the package; then [`load`], which the reader calls because only it
//! can read binary parts, copies every part those relationships reach, byte
//! for byte, with its content type.
//!
//! Writing: [`patch_xlsx`] puts the kept parts back into the archive
//! rust_xlsxwriter made, renaming any whose name it already used, and puts
//! the kept elements back into the workbook and worksheet parts where the
//! schema orders them, with fresh relationship ids.
//!
//! An element is claimed when something here writes it: the writer itself,
//! or a work package whose reader took it into the sheet. That second test
//! is made on the sheet after the packages have read it, so an element stays
//! kept until the package that understands it reads it ([`claimed`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read, Write};
use std::ops::Range as Span;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use super::parts::{BookSource, SheetSource, resolve};
use super::xml::{esc, tree};
use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::Book;
use crate::formula::lexer::{Tok, tokenize};
use crate::formula::rewrite::{Edit, rewrite};
use crate::sheet::{Sheet, SheetPart, shift_index};

/// The relationships namespace attributes such as `r:id` are in.
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// What kind of package the file is, by the content type of its workbook
/// part: a workbook or a template, with or without macros.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Package {
    /// .xlsx
    #[default]
    Workbook,
    /// .xlsm
    MacroWorkbook,
    /// .xltx
    Template,
    /// .xltm
    MacroTemplate,
}

const MAIN_TYPES: [(Package, &str); 4] = [
    (Package::Workbook, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"),
    (Package::MacroWorkbook, "application/vnd.ms-excel.sheet.macroEnabled.main+xml"),
    (Package::Template, "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml"),
    (Package::MacroTemplate, "application/vnd.ms-excel.template.macroEnabled.main+xml"),
];

impl Package {
    /// The content type of the workbook part.
    pub fn content_type(self) -> &'static str {
        MAIN_TYPES.iter().find(|(p, _)| *p == self).map_or(MAIN_TYPES[0].1, |(_, t)| t)
    }

    fn from_content_type(t: &str) -> Self {
        MAIN_TYPES.iter().find(|(_, m)| m.eq_ignore_ascii_case(t.trim())).map_or(Package::Workbook, |(p, _)| *p)
    }

    /// The package a file name's extension asks for: .xlsm, .xltx and .xltm,
    /// else a plain workbook.
    pub fn from_path(p: &std::path::Path) -> Self {
        match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("xlsm") => Package::MacroWorkbook,
            Some("xltx") => Package::Template,
            Some("xltm") => Package::MacroTemplate,
            _ => Package::Workbook,
        }
    }

    /// Whether the package may carry a VBA project.
    pub fn has_macros(self) -> bool {
        matches!(self, Package::MacroWorkbook | Package::MacroTemplate)
    }
}

/// One relationship from a part: its id, full type URI, and target (a part
/// name, or the URL itself when the target is external).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Rel {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub external: bool,
}

/// What the file had beyond the cells, kept to be written back unchanged.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct KeptParts {
    /// Parts of the archive as they were read: the theme, a VBA project,
    /// custom XML, and every part a kept relationship reaches, each with its
    /// own relationships part. (part name, bytes).
    pub parts: Vec<(String, Vec<u8>)>,
    /// The content type the file gave each kept part by name.
    pub types: Vec<(String, String)>,
    /// The content type the file gave each extension a kept part has.
    pub defaults: Vec<(String, String)>,
    /// Relationships of the package (`_rels/.rels`) and of the workbook part
    /// that are kept, such as custom properties, custom XML and the VBA
    /// project.
    pub package_rels: Vec<Rel>,
    pub book_rels: Vec<Rel>,
    /// Elements of the workbook part kept as XML text, self-contained:
    /// external references, custom views, extensions.
    pub book_elements: Vec<String>,
    pub package: Package,
    /// The workbook's VBA code name (`workbookPr codeName`).
    pub vba_name: Option<String>,
    /// The size of font 0, the workbook's default font, when it is not 11.
    pub default_size: Option<f32>,
    /// Calculation settings from `calcPr` the writer has no setting for:
    /// manual calculation, iteration.
    pub calc: Vec<(String, String)>,
    /// What the file had that is not kept, in words for the Info page.
    pub lost: Vec<String>,
}

/// Whether a sheet shows in the tab bar.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Visibility {
    #[default]
    Visible,
    /// Hidden, and listed under Unhide.
    Hidden,
    /// Hidden so only VBA can show it again.
    VeryHidden,
}

/// What one worksheet part had that the sheet does not model.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetKept {
    /// Elements kept as XML text, each self-contained (it declares the
    /// namespaces it uses), with the relationship ids of the file.
    pub elements: Vec<String>,
    /// The relationships those elements use, and comments and pivot tables,
    /// which the worksheet reaches through a relationship alone.
    pub rels: Vec<Rel>,
    pub visibility: Visibility,
    /// The zoom, in percent, when it is not 100.
    pub zoom: Option<u16>,
    /// The sheet's VBA code name (`sheetPr codeName`).
    pub vba_name: Option<String>,
    /// Outline levels (1 to 7) of grouped rows and columns.
    pub row_levels: Vec<(u32, u8)>,
    pub col_levels: Vec<(u32, u8)>,
    /// Built-in names local to the sheet (`_xlnm.Print_Area` and the like),
    /// as (name, formula without '=').
    pub names: Vec<(String, String)>,
    /// What the sheet had that is not kept, in words for the Info page.
    pub lost: Vec<String>,
}

/// Note a feature that saving will lose, once.
pub(crate) fn lose(list: &mut Vec<String>, what: &str) {
    if !list.iter().any(|l| l == what) {
        list.push(what.to_string());
    }
}

/// Worksheet elements in the order the schema (CT_Worksheet) gives them.
const SHEET_ORDER: [&str; 39] = [
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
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

/// Workbook elements in the order the schema (CT_Workbook) gives them.
const BOOK_ORDER: [&str; 19] = [
    "fileVersion",
    "fileSharing",
    "workbookPr",
    "workbookProtection",
    "bookViews",
    "sheets",
    "functionGroups",
    "externalReferences",
    "definedNames",
    "calcPr",
    "oleSize",
    "customWorkbookViews",
    "pivotCaches",
    "smartTagPr",
    "smartTagTypes",
    "webPublishing",
    "fileRecoveryPr",
    "webPublishObjects",
    "extLst",
];

/// Whether a worksheet element is written by this application, so keeping
/// it as well would write it twice: by the writer itself, or by the work
/// package that read it into the sheet. The package tests look at the sheet
/// after every package has read it, so what a package has not read (or not
/// yet learnt to read) stays kept.
///
/// This is the question `parts.rs` would answer if each package registered
/// the elements it owns; see the WP11 report's hooks.
pub(crate) fn claimed(name: &str, sheet: &Sheet) -> bool {
    match name {
        // Written from the sheet by xlsx_write, or always by rust_xlsxwriter.
        "sheetPr" | "dimension" | "sheetViews" | "sheetFormatPr" | "cols" | "sheetData" | "mergeCells" | "autoFilter" | "pageMargins" => true,
        // WP1 reads and writes all of these, extensions included.
        "conditionalFormatting" | "dataValidations" => true,
        // WP2: the sort state of the filter.
        "sortState" => sheet.filter.as_ref().is_some_and(|f| f.sort.is_some()),
        // WP3: charts, pictures and shapes.
        "drawing" => sheet.drawings != Default::default(),
        // WP6: tables.
        "tableParts" => sheet.tables != Default::default(),
        // WP7: notes, comments and hyperlinks.
        "hyperlinks" | "legacyDrawing" => sheet.notes != Default::default(),
        // WP8: page setup, breaks, header and footer.
        "printOptions" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" => sheet.print != Default::default(),
        // WP9: protection.
        "sheetProtection" | "protectedRanges" => sheet.protection.is_some(),
        _ => false,
    }
}

/// Relationships a worksheet has without an element naming them, by the
/// last segment of their type, and whether they are kept for this sheet.
fn kept_without_element(kind: &str, sheet: &Sheet) -> bool {
    match last_segment(kind) {
        "comments" | "threadedComment" => sheet.notes == Default::default(),
        "pivotTable" => sheet.pivots == Default::default(),
        _ => false,
    }
}

/// Workbook relationships kept whether or not an element names them.
const BOOK_RELS_KEPT: [&str; 4] = ["vbaProject", "customXml", "connections", "person"];

/// Package relationships the writer makes itself.
const PACKAGE_RELS_MADE: [&str; 4] = ["officeDocument", "core-properties", "extended-properties", "thumbnail"];

/// Parts the writer makes and the kept copies replace, so what the file said
/// in them (the theme's colours and fonts, the title and author) survives.
const REPLACED: [&str; 2] = ["xl/theme/theme1.xml", "docProps/core.xml"];

/// Parts the writer makes from the model, never copied.
fn made_here(part: &str) -> bool {
    let p = part.to_ascii_lowercase();
    p == "xl/workbook.xml"
        || p == "xl/styles.xml"
        || p == "xl/sharedstrings.xml"
        || p == "xl/calcchain.xml"
        || p.starts_with("xl/worksheets/")
        || p.starts_with("xl/theme/")
        || p.starts_with("docprops/core.")
        || p.starts_with("docprops/app.")
        || p == "[content_types].xml"
}

/// A VBA code name rust_xlsxwriter accepts: a letter, then letters, digits
/// and underscores, at most 31 in all.
fn vba_name_ok(name: &str) -> bool {
    name.encode_utf16().count() <= 31
        && name.chars().next().is_some_and(char::is_alphabetic)
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn last_segment(kind: &str) -> &str {
    kind.rsplit('/').next().unwrap_or(kind)
}

/// The relationships part of a part: `xl/_rels/workbook.xml.rels` for
/// `xl/workbook.xml`.
fn rels_path(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

fn dir_of(part: &str) -> &str {
    part.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Read a relationships part, with internal targets resolved to part names
/// against the folder of the part that owns it.
fn parse_rels(xml: &str, dir: &str) -> Vec<Rel> {
    let Ok(root) = tree(xml) else { return Vec::new() };
    root.all("Relationship")
        .filter_map(|r| {
            let external = r.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("external"));
            let target = r.attr("Target")?;
            Some(Rel {
                id: r.attr("Id")?.to_string(),
                kind: r.attr("Type").unwrap_or_default().to_string(),
                target: if external { target.to_string() } else { resolve(dir, target) },
                external,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Scanning XML text without building it.

/// The elements directly inside the root: local name and byte span. A
/// worksheet's `sheetData`, which can be most of a large file, is found by
/// text search and not parsed.
fn top_elements(xml: &str) -> Vec<(String, Span<usize>)> {
    let mut out = Vec::new();
    match data_span(xml) {
        Some(span) => {
            scan(&xml[..span.start], 0, 0, &mut out);
            out.push(("sheetData".to_string(), span.clone()));
            scan(&xml[span.end..], span.end, 1, &mut out);
        }
        None => scan(xml, 0, 0, &mut out),
    }
    out
}

/// Where `<sheetData>` starts and its closing tag ends, prefixed or not.
fn data_span(xml: &str) -> Option<Span<usize>> {
    let is_name_char = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.';
    let bytes = xml.as_bytes();
    let follows = |i: usize| bytes.get(i).is_some_and(|&c| c == b'>' || c == b'/' || c.is_ascii_whitespace());
    let mut from = 0;
    let start = loop {
        let i = from + xml[from..].find("sheetData")?;
        let mut j = i;
        while j > 0 && (is_name_char(bytes[j - 1]) || bytes[j - 1] == b':') {
            j -= 1;
        }
        if j > 0 && bytes[j - 1] == b'<' && follows(i + "sheetData".len()) {
            break j - 1;
        }
        from = i + 1;
    };
    let open_end = start + xml[start..].find('>')? + 1;
    if xml[..open_end].ends_with("/>") {
        return Some(start..open_end);
    }
    let close = xml.rfind("sheetData>")?;
    (close > open_end).then_some(start..close + "sheetData>".len())
}

/// Record the elements at depth 1 of a fragment that starts at `depth`.
fn scan(fragment: &str, base: usize, depth: usize, out: &mut Vec<(String, Span<usize>)>) {
    let mut reader = Reader::from_str(fragment);
    reader.config_mut().check_end_names = false;
    let mut depth = depth;
    let mut open: Option<(String, usize)> = None;
    loop {
        let at = reader.buffer_position() as usize;
        let Ok(ev) = reader.read_event() else { return };
        let now = reader.buffer_position() as usize;
        match ev {
            Event::Start(e) => {
                if depth == 1 {
                    open = Some((local_name(e.name().as_ref()), base + at));
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some((name, start)) = open.take()
                {
                    out.push((name, start..base + now));
                }
            }
            Event::Empty(e) if depth == 1 => out.push((local_name(e.name().as_ref()), base + at..base + now)),
            Event::Eof => return,
            _ => {}
        }
    }
}

fn local_name(raw: &str) -> String {
    raw.rsplit(':').next().unwrap_or_default().to_string()
}

/// The namespaces the root element declares, as (prefix, URI); the default
/// namespace has the empty prefix.
fn root_namespaces(xml: &str) -> Vec<(String, String)> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                return e
                    .attributes()
                    .with_checks(false)
                    .flatten()
                    .filter_map(|a| {
                        let key: &str = a.key.as_ref();
                        let prefix = if key == "xmlns" { String::new() } else { key.strip_prefix("xmlns:")?.to_string() };
                        Some((prefix, a.value.to_string()))
                    })
                    .collect();
            }
            Ok(Event::Eof) | Err(_) => return Vec::new(),
            _ => {}
        }
    }
}

/// Whether `text` uses a namespace prefix: as `p:name`, or by name in an
/// attribute such as `Requires="p"`.
fn uses_prefix(text: &str, prefix: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(prefix).any(|(i, _)| {
        let before = if i == 0 { b' ' } else { bytes[i - 1] };
        let after = bytes.get(i + prefix.len()).copied().unwrap_or(b' ');
        !(before.is_ascii_alphanumeric() || before == b'_' || before == b':') && matches!(after, b':' | b'"' | b' ')
    })
}

/// An element made to stand alone: every namespace of the root it uses is
/// declared on its own start tag.
fn self_contained(text: &str, ns: &[(String, String)]) -> String {
    let name_end = text.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(text.len());
    let tag_end = text.find('>').unwrap_or(text.len());
    let tag = &text[..tag_end];
    let mut decls = String::new();
    for (prefix, uri) in ns {
        if prefix.is_empty() || prefix == "xml" || tag.contains(&format!("xmlns:{prefix}=")) || !uses_prefix(text, prefix) {
            continue;
        }
        decls.push_str(&format!(" xmlns:{prefix}=\"{}\"", esc(uri)));
    }
    format!("{}{decls}{}", &text[..name_end], &text[name_end..])
}

/// The name an element is ordered and claimed by: its own, or for markup
/// compatibility's `AlternateContent`, that of the element it wraps.
fn effective_name(name: &str, text: &str) -> String {
    if name != "AlternateContent" {
        return name.to_string();
    }
    tree(text)
        .ok()
        .and_then(|t| t.find("Choice").and_then(|c| c.children.first()).map(|c| c.name.clone()))
        .unwrap_or_else(|| name.to_string())
}

/// The prefixes bound to the relationships namespace in `text` or the root.
fn rel_prefixes(text: &str, ns: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = ns.iter().filter(|(p, u)| u == REL_NS && !p.is_empty()).map(|(p, _)| p.clone()).collect();
    for (i, _) in text.match_indices(&format!("=\"{REL_NS}\"")) {
        let head = &text[..i];
        if let Some(j) = head.rfind("xmlns:") {
            let p = head[j + 6..].to_string();
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Every relationship id an element names (`r:id="rId3"` and any other
/// attribute in the relationships namespace), with the span of the value.
fn rel_refs(text: &str, prefixes: &[String]) -> Vec<(Span<usize>, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for p in prefixes {
        let pat = format!("{p}:");
        for (i, _) in text.match_indices(&pat) {
            if i == 0 || !bytes[i - 1].is_ascii_whitespace() {
                continue;
            }
            let rest = &text[i + pat.len()..];
            let Some(eq) = rest.find('=') else { continue };
            if !rest[..eq].chars().all(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let after = &rest[eq + 1..];
            let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { continue };
            let start = i + pat.len() + eq + 2;
            let Some(len) = text[start..].find(quote) else { continue };
            out.push((start..start + len, text[start..start + len].to_string()));
        }
    }
    out.sort_by_key(|(s, _)| s.start);
    out
}

/// An element with its relationship ids changed by `map`, in one pass.
fn remap_ids(text: &str, prefixes: &[String], map: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (span, id) in rel_refs(text, prefixes) {
        if let Some(new) = map.get(&id) {
            out.push_str(&text[last..span.start]);
            out.push_str(new);
            last = span.end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The `ext` children of an `extLst` that a work package does not write
/// (WP1 writes the x14 conditional formats and validations), joined.
fn kept_extensions(ext_list: &str) -> String {
    top_elements(ext_list)
        .into_iter()
        .filter(|(name, _)| name == "ext")
        .map(|(_, span)| &ext_list[span])
        .filter(|ext| {
            let first = top_elements(ext).into_iter().next().map(|(n, _)| n).unwrap_or_default();
            first != "conditionalFormattings" && first != "dataValidations"
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Reading.

/// Keep what the worksheet part has that nothing reads.
pub(crate) fn read_sheet(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let xml = src.xml;
    let ns = root_namespaces(xml);
    let rels = src.part(&rels_path(src.path)).map(|x| parse_rels(&x, dir_of(src.path))).unwrap_or_default();
    let mut elements = Vec::new();
    for (name, span) in top_elements(xml) {
        let text = &xml[span];
        let name = effective_name(&name, text);
        match name.as_str() {
            "sheetPr" => sheet.kept.vba_name = tree(text).ok().and_then(|t| t.attr("codeName").filter(|n| vba_name_ok(n)).map(str::to_string)),
            "sheetViews" => {
                sheet.kept.zoom = tree(text)
                    .ok()
                    .and_then(|t| t.find("sheetView").and_then(|v| v.attrs.num::<u16>("zoomScale")))
                    .filter(|&z| z != 100 && (10..=400).contains(&z));
            }
            "extLst" => {
                let exts = kept_extensions(text);
                if !exts.is_empty() {
                    elements.push(self_contained(&format!("<extLst>{exts}</extLst>"), &ns));
                }
            }
            n if !SHEET_ORDER.contains(&n) || claimed(n, sheet) => {}
            _ => elements.push(self_contained(text, &ns)),
        }
    }
    // The relationships the kept elements name, and those kept for
    // themselves.
    let mut used: HashSet<String> = HashSet::new();
    for e in &elements {
        used.extend(rel_refs(e, &rel_prefixes(e, &ns)).into_iter().map(|(_, id)| id));
    }
    let rels: Vec<Rel> = rels.into_iter().filter(|r| used.contains(&r.id) || kept_without_element(&r.kind, sheet)).collect();
    sheet.kept.elements = elements;
    sheet.kept.rels = rels;
    Ok(())
}

/// Keep the parts of the workbook and the package nothing reads: elements
/// of the workbook part, its relationships and the package's, the built-in
/// names, the VBA code name and the calculation settings.
pub(crate) fn read_book(src: &mut BookSource, book: &mut Book) -> Result<(), String> {
    let Some(xml) = src.part("xl/workbook.xml") else { return Ok(()) };
    let ns = root_namespaces(&xml);
    let rels = src.part("xl/_rels/workbook.xml.rels").map(|x| parse_rels(&x, "xl")).unwrap_or_default();
    let mut elements = Vec::new();
    for (name, span) in top_elements(&xml) {
        let text = &xml[span];
        let name = effective_name(&name, text);
        match name.as_str() {
            "workbookPr" => book.kept.vba_name = tree(text).ok().and_then(|t| t.attr("codeName").filter(|n| vba_name_ok(n)).map(str::to_string)),
            "calcPr" => {
                if let Ok(t) = tree(text) {
                    book.kept.calc = ["calcMode", "iterate", "iterateCount", "iterateDelta", "fullPrecision", "refMode"]
                        .iter()
                        .filter_map(|k| Some((k.to_string(), t.attr(k)?.to_string())))
                        .collect();
                }
            }
            "definedNames" => read_builtin_names(text, book),
            "extLst" => {
                let exts = kept_extensions(text);
                if !exts.is_empty() {
                    elements.push(self_contained(&format!("<extLst>{exts}</extLst>"), &ns));
                }
            }
            "workbookProtection" if book.parts.protection.is_none() => elements.push(self_contained(text, &ns)),
            "pivotCaches" if book.parts.pivot_caches.is_empty() => elements.push(self_contained(text, &ns)),
            "fileSharing" | "functionGroups" | "externalReferences" | "oleSize" | "customWorkbookViews" | "smartTagPr" | "smartTagTypes"
            | "webPublishing" | "fileRecoveryPr" | "webPublishObjects" => elements.push(self_contained(text, &ns)),
            _ => {}
        }
    }
    let mut used: HashSet<String> = HashSet::new();
    for e in &elements {
        used.extend(rel_refs(e, &rel_prefixes(e, &ns)).into_iter().map(|(_, id)| id));
    }
    for r in &rels {
        match last_segment(&r.kind) {
            "chartsheet" => lose(&mut book.kept.lost, "Chart sheets"),
            "dialogsheet" => lose(&mut book.kept.lost, "Excel 5 dialog sheets"),
            "xlMacrosheet" | "xlIntlMacrosheet" => lose(&mut book.kept.lost, "Excel 4 macro sheets"),
            "revisionHeaders" => lose(&mut book.kept.lost, "Change history of a shared workbook"),
            k if k.starts_with("rdRichValue") || k.starts_with("richValue") => lose(&mut book.kept.lost, "Pictures placed in cells"),
            _ => {}
        }
    }
    book.kept.book_rels = rels.into_iter().filter(|r| used.contains(&r.id) || BOOK_RELS_KEPT.contains(&last_segment(&r.kind))).collect();
    book.kept.package_rels = src
        .part("_rels/.rels")
        .map(|x| parse_rels(&x, ""))
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !PACKAGE_RELS_MADE.contains(&last_segment(&r.kind)))
        .collect();
    book.kept.book_elements = elements;
    Ok(())
}

/// The built-in names local to a sheet (print area, print titles and the
/// rest Excel prefixes with `_xlnm.`), which the reader leaves out of the
/// workbook's names, onto their sheets. The filter's own name is made again
/// by the writer, and print titles a package has read are its to write.
fn read_builtin_names(text: &str, book: &mut Book) {
    let Ok(t) = tree(text) else { return };
    for n in t.all("definedName") {
        let Some(name) = n.attr("name").filter(|n| n.starts_with("_xlnm.")) else { continue };
        let Some(sheet) = n.attrs.num::<usize>("localSheetId").and_then(|i| book.sheets.get_mut(i)) else { continue };
        let titles = sheet.print.title_rows.is_some() || sheet.print.title_cols.is_some();
        if name == "_xlnm._FilterDatabase" || (name == "_xlnm.Print_Titles" && titles) {
            continue;
        }
        let refers = n.text.trim().trim_start_matches('=').to_string();
        sheet.kept.names.push((name.to_string(), refers));
    }
}

/// Copy every part the kept relationships reach, with its own
/// relationships part, byte for byte, and the content type the file gave
/// each; and the theme and document properties, which replace the ones the
/// writer makes. Called by the reader after [`read_book`].
pub(crate) fn load(book: &mut Book, read: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
    let text = |b: Vec<u8>| String::from_utf8(b).ok();
    let types = read("[Content_Types].xml").and_then(text).and_then(|x| tree(&x).ok()).unwrap_or_default();
    let mut overrides: HashMap<String, String> = HashMap::new();
    for o in types.all("Override") {
        if let (Some(p), Some(t)) = (o.attr("PartName"), o.attr("ContentType")) {
            overrides.insert(p.trim_start_matches('/').to_ascii_lowercase(), t.to_string());
        }
    }
    let defaults: HashMap<String, String> = types
        .all("Default")
        .filter_map(|d| Some((d.attr("Extension")?.to_ascii_lowercase(), d.attr("ContentType")?.to_string())))
        .collect();
    let kept = &mut book.kept;
    kept.package = overrides.get("xl/workbook.xml").map(|t| Package::from_content_type(t)).unwrap_or_default();

    let book_rels = read("xl/_rels/workbook.xml.rels").and_then(text).map(|x| parse_rels(&x, "xl")).unwrap_or_default();
    let package_rels = read("_rels/.rels").and_then(text).map(|x| parse_rels(&x, "")).unwrap_or_default();
    let theme = book_rels.iter().find(|r| last_segment(&r.kind) == "theme").map(|r| r.target.clone());
    let core = package_rels.iter().find(|r| last_segment(&r.kind) == "core-properties").map(|r| r.target.clone());
    for (from, to) in [(theme, REPLACED[0]), (core, REPLACED[1])] {
        if let Some(bytes) = from.and_then(|p| read(&p)) {
            kept.parts.push((to.to_string(), bytes));
        }
    }

    let mut queue: VecDeque<String> = kept
        .package_rels
        .iter()
        .chain(&kept.book_rels)
        .chain(book.sheets.iter().flat_map(|s| s.kept.rels.iter()))
        .filter(|r| !r.external)
        .map(|r| r.target.clone())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(part) = queue.pop_front() {
        if made_here(&part) || !seen.insert(part.to_ascii_lowercase()) {
            continue;
        }
        let Some(bytes) = read(&part) else { continue };
        let lower = part.to_ascii_lowercase();
        if let Some(t) = overrides.get(&lower) {
            kept.types.push((part.clone(), t.clone()));
        } else if let Some((ext, t)) = lower.rsplit_once('.').and_then(|(_, ext)| Some((ext.to_string(), defaults.get(ext)?.clone())))
            && !kept.defaults.iter().any(|(e, _)| *e == ext)
        {
            kept.defaults.push((ext, t));
        }
        kept.parts.push((part.clone(), bytes));
        let rp = rels_path(&part);
        if let Some(rb) = read(&rp) {
            if let Ok(x) = std::str::from_utf8(&rb) {
                queue.extend(parse_rels(x, dir_of(&part)).into_iter().filter(|r| !r.external).map(|r| r.target));
            }
            kept.parts.push((rp, rb));
        }
    }
}

// ---------------------------------------------------------------------------
// Writing.

/// Whether the finished archive needs anything put back.
pub(crate) fn wants_patch(book: &Book) -> bool {
    let k = &book.kept;
    k.package != Package::Workbook
        || !k.parts.is_empty()
        || !k.book_elements.is_empty()
        || !k.book_rels.is_empty()
        || !k.package_rels.is_empty()
        || !k.calc.is_empty()
        || book.sheets().iter().any(|s| !s.kept.elements.is_empty() || !s.kept.rels.is_empty() || !s.kept.names.is_empty())
}

/// One part whose relationships and elements are put back: the package,
/// the workbook or a worksheet.
struct Owner {
    /// The part, as rust_xlsxwriter named it.
    part: String,
    order: &'static [&'static str],
    elements: Vec<String>,
    rels: Vec<Rel>,
    /// Namespace prefixes of `r:id` in the elements.
    prefixes: Vec<Vec<String>>,
}

/// Put the kept parts back into the finished archive, and the kept
/// elements into the parts rust_xlsxwriter wrote.
pub(crate) fn patch_xlsx(book: &Book, files: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let kept = &book.kept;
    let macros = kept.package.has_macros();
    let file = |files: &[(String, Vec<u8>)], name: &str| files.iter().position(|(n, _)| n == name);

    // The parts the writer made that the kept ones replace.
    for (name, bytes) in kept.parts.iter().filter(|(n, _)| REPLACED.contains(&n.as_str())) {
        if let Some(i) = file(files, name) {
            files[i].1 = if name == REPLACED[1] { core_properties(bytes, &files[i].1) } else { bytes.clone() };
        }
    }

    // What each owner gets back. A part one sheet already took (a sheet
    // copied in the application shares its kept parts with the original)
    // goes to the first only.
    let mut owners: Vec<Owner> = Vec::new();
    owners.push(Owner {
        part: "_rels/.rels".to_string(),
        order: &[],
        elements: Vec::new(),
        rels: kept.package_rels.clone(),
        prefixes: Vec::new(),
    });
    let book_rels: Vec<Rel> = kept.book_rels.iter().filter(|r| macros || last_segment(&r.kind) != "vbaProject").cloned().collect();
    owners.push(Owner { part: "xl/workbook.xml".to_string(), order: &BOOK_ORDER, elements: kept.book_elements.clone(), rels: book_rels, prefixes: Vec::new() });
    let mut taken: HashSet<String> = HashSet::new();
    for (i, sheet) in book.sheets().iter().enumerate() {
        let part = format!("xl/worksheets/sheet{}.xml", i + 1);
        let mut owner = Owner { part, order: &SHEET_ORDER, elements: Vec::new(), rels: Vec::new(), prefixes: Vec::new() };
        let ours: HashMap<&str, &Rel> = sheet.kept.rels.iter().map(|r| (r.id.as_str(), r)).collect();
        let present: HashSet<String> = file(files, &owner.part)
            .map(|f| top_elements(&String::from_utf8_lossy(&files[f].1)).into_iter().map(|(n, _)| n).collect())
            .unwrap_or_default();
        for e in &sheet.kept.elements {
            let name = element_name(e);
            if name != "extLst" && present.contains(&name) {
                continue;
            }
            let prefixes = rel_prefixes(e, &[]);
            let refs: Vec<&Rel> = rel_refs(e, &prefixes).iter().filter_map(|(_, id)| ours.get(id.as_str()).copied()).collect();
            if refs.iter().any(|r| !r.external && taken.contains(&r.target)) {
                continue;
            }
            for r in refs {
                if !owner.rels.iter().any(|o| o.id == r.id) {
                    owner.rels.push(r.clone());
                }
            }
            owner.elements.push(e.clone());
            owner.prefixes.push(prefixes);
        }
        for r in &sheet.kept.rels {
            if kept_without_element(&r.kind, sheet) && !taken.contains(&r.target) && !owner.rels.iter().any(|o| o.id == r.id) {
                owner.rels.push(r.clone());
            }
        }
        taken.extend(owner.rels.iter().filter(|r| !r.external).map(|r| r.target.clone()));
        owners.push(owner);
    }
    for o in owners.iter_mut().filter(|o| o.prefixes.len() != o.elements.len()) {
        o.prefixes = o.elements.iter().map(|e| rel_prefixes(e, &[])).collect();
    }

    // Every kept part the relationships reach, renamed where the writer
    // used the name.
    let stored: HashMap<&str, &[u8]> = kept.parts.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let mut reach: Vec<String> = Vec::new();
    let mut queue: VecDeque<String> = owners.iter().flat_map(|o| o.rels.iter()).filter(|r| !r.external).map(|r| r.target.clone()).collect();
    while let Some(p) = queue.pop_front() {
        if reach.contains(&p) || !stored.contains_key(p.as_str()) || REPLACED.contains(&p.as_str()) {
            continue;
        }
        if let Some(rb) = stored.get(rels_path(&p).as_str()).and_then(|b| std::str::from_utf8(b).ok()) {
            queue.extend(parse_rels(rb, dir_of(&p)).into_iter().filter(|r| !r.external).map(|r| r.target));
        }
        reach.push(p);
    }
    let mut names: HashSet<String> = files.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
    let mut renamed: HashMap<String, String> = HashMap::new();
    for p in &reach {
        if names.contains(&p.to_ascii_lowercase()) {
            let fresh = fresh_name(p, &names);
            renamed.insert(p.clone(), fresh);
        }
        names.insert(renamed.get(p).unwrap_or(p).to_ascii_lowercase());
    }
    let final_name = |p: &str| renamed.get(p).cloned().unwrap_or_else(|| p.to_string());

    let mut overrides: Vec<(String, String)> = Vec::new();
    let mut defaults: Vec<(String, String)> = Vec::new();
    for p in &reach {
        let name = final_name(p);
        files.push((name.clone(), stored[p.as_str()].to_vec()));
        let rp = rels_path(p);
        if let Some(rb) = stored.get(rp.as_str()) {
            let bytes = match std::str::from_utf8(rb) {
                Ok(x) if p != &name || parse_rels(x, dir_of(p)).iter().any(|r| !r.external && renamed.contains_key(&r.target)) => {
                    rels_xml(&parse_rels(x, dir_of(p)).into_iter().map(|r| retarget_rel(r, &final_name)).collect::<Vec<_>>()).into_bytes()
                }
                _ => rb.to_vec(),
            };
            files.push((rels_path(&name), bytes));
        }
        if let Some((_, t)) = kept.types.iter().find(|(n, _)| n == p) {
            overrides.push((name, t.clone()));
        } else if let Some(ext) = p.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
            && let Some((_, t)) = kept.defaults.iter().find(|(e, _)| *e == ext)
            && !defaults.iter().any(|(e, _)| *e == ext)
        {
            defaults.push((ext, t.clone()));
        }
    }

    // Each owner's relationships, with fresh ids, and its elements.
    for (i, owner) in owners.iter().enumerate() {
        if owner.rels.is_empty() && owner.elements.is_empty() {
            continue;
        }
        let rp = if owner.part == "_rels/.rels" { owner.part.clone() } else { rels_path(&owner.part) };
        let ids = add_rels(files, &rp, &owner.rels, &final_name);
        if owner.elements.is_empty() {
            continue;
        }
        let Some(f) = file(files, &owner.part) else { continue };
        let xml = String::from_utf8_lossy(&files[f].1).into_owned();
        let elements: Vec<String> = owner.elements.iter().zip(&owner.prefixes).map(|(e, p)| remap_ids(e, p, &ids)).collect();
        let mut xml = insert_elements(&xml, owner.order, &elements);
        if i == 1 {
            xml = add_builtin_names(&xml, book);
            xml = add_calc(&xml, &kept.calc);
        }
        files[f].1 = xml.into_bytes();
    }
    // Names and calculation settings when the workbook had no elements kept.
    if owners[1].elements.is_empty()
        && let Some(f) = file(files, "xl/workbook.xml")
    {
        let xml = String::from_utf8_lossy(&files[f].1).into_owned();
        files[f].1 = add_calc(&add_builtin_names(&xml, book), &kept.calc).into_bytes();
    }

    if let Some(f) = file(files, "[Content_Types].xml") {
        let mut xml = String::from_utf8_lossy(&files[f].1).into_owned();
        xml = xml.replace(Package::Workbook.content_type(), kept.package.content_type());
        let mut add = String::new();
        for (ext, t) in defaults {
            if !xml.to_ascii_lowercase().contains(&format!("extension=\"{ext}\"")) {
                add.push_str(&format!("<Default Extension=\"{}\" ContentType=\"{}\"/>", esc(&ext), esc(&t)));
            }
        }
        for (name, t) in overrides {
            add.push_str(&format!("<Override PartName=\"/{}\" ContentType=\"{}\"/>", esc(&name), esc(&t)));
        }
        if let Some(end) = xml.rfind("</Types>") {
            xml.insert_str(end, &add);
        }
        files[f].1 = xml.into_bytes();
    }
    Ok(())
}

/// The kept document properties (title, author, keywords) with the time of
/// this save, which the writer's own copy has.
fn core_properties(kept: &[u8], made: &[u8]) -> Vec<u8> {
    let (Ok(kept), Ok(made)) = (std::str::from_utf8(kept), std::str::from_utf8(made)) else { return kept.to_vec() };
    let span = |x: &str| -> Option<Span<usize>> {
        let open = x.find("modified")?;
        let start = open + x[open..].find('>')? + 1;
        let end = start + x[start..].find("</")?;
        Some(start..end)
    };
    match (span(kept), span(made)) {
        (Some(k), Some(m)) => format!("{}{}{}", &kept[..k.start], &made[m], &kept[k.end..]).into_bytes(),
        _ => kept.as_bytes().to_vec(),
    }
}

/// A name the archive does not use yet, in the same folder with the same
/// extension: `xl/drawings/drawing1.xml` becomes `xl/drawings/drawing2.xml`.
fn fresh_name(part: &str, used: &HashSet<String>) -> String {
    let (stem, ext) = part.rsplit_once('.').map_or((part, ""), |(s, e)| (s, e));
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let dot = if ext.is_empty() { "" } else { "." };
    (1..)
        .map(|n| format!("{stem}{n}{dot}{ext}"))
        .find(|c| !used.contains(&c.to_ascii_lowercase()))
        .unwrap_or_else(|| part.to_string())
}

fn retarget_rel(mut r: Rel, final_name: &dyn Fn(&str) -> String) -> Rel {
    if !r.external {
        r.target = final_name(&r.target);
    }
    r
}

/// A relationships part, every internal target written absolute.
fn rels_xml(rels: &[Rel]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for r in rels {
        x.push_str(&rel_xml(&r.id, r));
    }
    x.push_str("</Relationships>");
    x
}

fn rel_xml(id: &str, r: &Rel) -> String {
    let (target, mode) = if r.external { (r.target.clone(), " TargetMode=\"External\"") } else { (format!("/{}", r.target), "") };
    format!("<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{mode}/>", esc(id), esc(&r.kind), esc(&target))
}

/// Add relationships to a relationships part (made if missing), each with
/// an id the part does not use yet. Returns old id to new id.
fn add_rels(files: &mut Vec<(String, Vec<u8>)>, path: &str, rels: &[Rel], final_name: &dyn Fn(&str) -> String) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if rels.is_empty() {
        return map;
    }
    let at = match files.iter().position(|(n, _)| n == path) {
        Some(i) => i,
        None => {
            files.push((path.to_string(), rels_xml(&[]).into_bytes()));
            files.len() - 1
        }
    };
    let mut xml = String::from_utf8_lossy(&files[at].1).into_owned();
    let mut add = String::new();
    let mut n = 1;
    for r in rels {
        let id = loop {
            let id = format!("rIdK{n}");
            n += 1;
            if !xml.contains(&format!("\"{id}\"")) {
                break id;
            }
        };
        add.push_str(&rel_xml(&id, &retarget_rel(r.clone(), final_name)));
        map.insert(r.id.clone(), id);
    }
    if let Some(end) = xml.rfind("</Relationships>") {
        xml.insert_str(end, &add);
    }
    files[at].1 = xml.into_bytes();
    map
}

/// The name a kept element is ordered by.
fn element_name(e: &str) -> String {
    let name = e.trim_start_matches('<').split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or_default();
    effective_name(name.rsplit(':').next().unwrap_or(name), e)
}

/// Put elements into a part where `order` places them: before the first
/// element the part has that comes later. An element the part already has
/// is left out, except `extLst`, whose extensions join the part's own.
fn insert_elements(xml: &str, order: &[&str], elements: &[String]) -> String {
    let top = top_elements(xml);
    let rank = |n: &str| order.iter().position(|o| *o == n).unwrap_or(order.len().saturating_sub(1));
    let root_end = xml.rfind("</").unwrap_or(xml.len());
    let mut inserts: Vec<(usize, usize, String)> = Vec::new();
    for e in elements {
        let name = element_name(e);
        if let Some((_, span)) = top.iter().find(|(n, _)| *n == name) {
            if name == "extLst" {
                let inner = e.find('>').map(|i| &e[i + 1..]).unwrap_or_default();
                let inner = inner.rfind("</").map(|i| &inner[..i]).unwrap_or(inner);
                let close = span.start + xml[span.clone()].rfind("</").unwrap_or(span.len());
                inserts.push((close, rank(&name), inner.to_string()));
            }
            continue;
        }
        let r = rank(&name);
        let at = top.iter().find(|(n, _)| rank(n) > r && order.contains(&n.as_str())).map_or(root_end, |(_, s)| s.start);
        inserts.push((at, r, e.clone()));
    }
    inserts.sort_by_key(|(at, r, _)| (*at, *r));
    let mut out = String::with_capacity(xml.len() + inserts.iter().map(|(_, _, s)| s.len()).sum::<usize>());
    let mut last = 0;
    for (at, _, text) in inserts {
        out.push_str(&xml[last..at]);
        out.push_str(&text);
        last = at;
    }
    out.push_str(&xml[last..]);
    out
}

/// The sheets' kept built-in names, added to the workbook's `definedNames`
/// (made where the schema places it if the writer made none), each unless
/// the writer wrote the same name for the same sheet.
fn add_builtin_names(xml: &str, book: &Book) -> String {
    let mut add = String::new();
    let have = top_elements(xml).into_iter().find(|(n, _)| n == "definedNames").and_then(|(_, s)| tree(&xml[s]).ok()).unwrap_or_default();
    for (i, sheet) in book.sheets().iter().enumerate() {
        for (name, refers) in &sheet.kept.names {
            let local = i.to_string();
            if have.all("definedName").any(|d| d.attr("name") == Some(name) && d.attr("localSheetId") == Some(local.as_str()))
                || !names_live_sheets(refers, book)
            {
                continue;
            }
            add.push_str(&format!("<definedName name=\"{}\" localSheetId=\"{i}\">{}</definedName>", esc(name), esc(refers)));
        }
    }
    if add.is_empty() {
        xml.to_string()
    } else if have.name == "definedNames" {
        xml.replacen("</definedNames>", &format!("{add}</definedNames>"), 1)
    } else {
        insert_elements(xml, &BOOK_ORDER, &[format!("<definedNames>{add}</definedNames>")])
    }
}

/// Whether every sheet a formula names is in the book: a built-in name
/// kept from a sheet since renamed or deleted would name a missing sheet.
fn names_live_sheets(formula: &str, book: &Book) -> bool {
    tokenize(formula).is_ok_and(|tokens| {
        tokens.iter().all(|t| match &t.tok {
            Tok::Ref(Some(sheet), _) => book.sheet_index(sheet).is_some(),
            _ => true,
        })
    })
}

/// The kept calculation settings added to the writer's `calcPr`.
fn add_calc(xml: &str, calc: &[(String, String)]) -> String {
    let Some(at) = xml.find("<calcPr") else { return xml.to_string() };
    let tag_end = at + xml[at..].find('>').unwrap_or(0);
    let tag = &xml[at..tag_end];
    let add: String = calc.iter().filter(|(k, _)| !tag.contains(&format!(" {k}="))).map(|(k, v)| format!(" {k}=\"{}\"", esc(v))).collect();
    format!("{}{add}{}", &xml[..at + "<calcPr".len()], &xml[at + "<calcPr".len()..])
}

/// The archive as another kind of package: the workbook's content type
/// changed, and the VBA project taken out when the new kind has no macros.
pub(crate) fn retarget(bytes: Vec<u8>, to: Package) -> Result<Vec<u8>, String> {
    let zip_err = |e: zip::result::ZipError| format!("Could not write the file: {e}");
    let mut src = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(zip_err)?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(src.len());
    for i in 0..src.len() {
        let mut f = src.by_index(i).map_err(zip_err)?;
        let name = f.name().map_err(zip_err)?.to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).map_err(|e| e.to_string())?;
        files.push((name, data));
    }
    let mut gone: Vec<String> = Vec::new();
    if !to.has_macros()
        && let Some(i) = files.iter().position(|(n, _)| n == "xl/_rels/workbook.xml.rels")
    {
        let xml = String::from_utf8_lossy(&files[i].1).into_owned();
        let rels = parse_rels(&xml, "xl");
        if let Some(vba) = rels.iter().find(|r| last_segment(&r.kind) == "vbaProject") {
            gone.push(vba.target.clone());
            let rp = rels_path(&vba.target);
            if let Some(rb) = files.iter().find(|(n, _)| *n == rp).map(|(_, b)| String::from_utf8_lossy(b).into_owned()) {
                gone.extend(parse_rels(&rb, dir_of(&vba.target)).into_iter().filter(|r| !r.external).map(|r| r.target));
            }
            gone.push(rp);
            let keep: Vec<Rel> = rels.iter().filter(|r| r.id != vba.id).cloned().collect();
            files[i].1 = rels_xml(&keep).into_bytes();
        }
    }
    files.retain(|(n, _)| !gone.contains(n));
    for (name, data) in files.iter_mut() {
        if name == "[Content_Types].xml" {
            let mut xml = String::from_utf8_lossy(data).into_owned();
            for (_, t) in MAIN_TYPES {
                xml = xml.replace(&format!("\"{t}\""), &format!("\"{}\"", to.content_type()));
            }
            for g in &gone {
                if let Some(at) = xml.find(&format!("PartName=\"/{g}\"")) {
                    let start = xml[..at].rfind('<').unwrap_or(at);
                    let end = at + xml[at..].find("/>").map_or(0, |e| e + 2);
                    xml.replace_range(start..end, "");
                }
            }
            *data = xml.into_bytes();
        }
    }
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        out.start_file(name, opts).map_err(zip_err)?;
        out.write_all(&data).map_err(|e| e.to_string())?;
    }
    Ok(out.finish().map_err(zip_err)?.into_inner())
}

/// What saving this workbook would lose, in words for the Info page. Empty
/// when nothing would be.
pub fn dropped_features(book: &Book) -> Vec<String> {
    let mut out = Vec::new();
    for l in book.kept.lost.iter().chain(book.sheets().iter().flat_map(|s| s.kept.lost.iter())) {
        lose(&mut out, l);
    }
    out
}

// ---------------------------------------------------------------------------
// Following edits.

/// A range after rows (or columns) are inserted or deleted; None when it is
/// deleted entirely.
fn shift_range(r: Range, rows: bool, at: u32, count: u32, insert: bool) -> Option<Range> {
    let len = if rows { MAX_ROWS } else { MAX_COLS };
    let (lo, hi) = if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let nlo = shift_index(lo, at, count, insert, len).or_else(|| (!insert && hi >= at + count).then_some(at))?;
    let nhi = shift_index(hi, at, count, insert, len).or_else(|| if insert { Some(len - 1) } else { at.checked_sub(1).filter(|&h| h >= nlo) })?;
    Some(if rows {
        Range::new(CellRef::new(nlo, r.start.col), CellRef::new(nhi, r.end.col))
    } else {
        Range::new(CellRef::new(r.start.row, nlo), CellRef::new(r.end.row, nhi))
    })
}

/// Space-separated ranges (a `sqref`) shifted; ranges deleted entirely are
/// left out, and the list is left as it was if every one would be.
fn shift_ranges(list: &str, rows: bool, at: u32, count: u32, insert: bool) -> String {
    let moved: Vec<String> = list
        .split_whitespace()
        .filter_map(|r| match Range::parse(r) {
            Some(rg) => shift_range(rg, rows, at, count, insert).map(|m| m.a1()),
            None => Some(r.to_string()),
        })
        .collect();
    if moved.is_empty() { list.to_string() } else { moved.join(" ") }
}

/// `f` applied to the value of every `ref` and `sqref` attribute and the
/// text of every `sqref` element (as x14 extensions write them).
fn map_refs(xml: &str, f: &dyn Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let attr = ["ref=\"", "sqref=\""].iter().filter_map(|p| rest.find(p).map(|i| (i, p.len()))).min();
        let elem = rest.find(":sqref>").map(|i| (i, ":sqref>".len()));
        let next = match (attr, elem) {
            (Some(a), Some(e)) => Some(a.min(e)),
            (a, e) => a.or(e),
        };
        let Some((i, len)) = next else { break };
        let boundary = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
        let start = i + len;
        let end_char = if rest[i..start].ends_with('"') { '"' } else { '<' };
        let Some(n) = rest[start..].find(end_char) else { break };
        out.push_str(&rest[..start]);
        if boundary || end_char == '<' {
            out.push_str(&f(&rest[start..start + n]));
        } else {
            out.push_str(&rest[start..start + n]);
        }
        rest = &rest[start + n..];
    }
    out.push_str(rest);
    out
}

/// Kept elements, outline levels and built-in names follow inserted and
/// deleted rows and columns, and renamed sheets.
impl SheetPart for SheetKept {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        let len = if rows { MAX_ROWS } else { MAX_COLS };
        let levels = if rows { &mut self.row_levels } else { &mut self.col_levels };
        *levels = levels.iter().filter_map(|&(i, l)| Some((shift_index(i, at, count, insert, len)?, l))).collect();
        for e in &mut self.elements {
            *e = map_refs(e, &|v| shift_ranges(v, rows, at, count, insert));
        }
    }

    fn rewrite(&mut self, home: &str, edit: &Edit) {
        for (_, refers) in &mut self.names {
            if let Some(new) = rewrite(refers, home, edit) {
                *refers = new;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_elements_pass_over_sheet_data() {
        let xml = r#"<?xml version="1.0"?><x:worksheet xmlns:x="m" xmlns:r="rel"><x:sheetPr/><x:sheetData><x:row r="1"><x:c r="A1"><x:v>1</x:v></x:c></x:row></x:sheetData><x:hyperlinks><x:hyperlink ref="A1" r:id="rId2"/></x:hyperlinks><x:extLst><x:ext uri="u"/></x:extLst></x:worksheet>"#;
        let names: Vec<String> = top_elements(xml).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["sheetPr", "sheetData", "hyperlinks", "extLst"]);
        let (_, span) = top_elements(xml).into_iter().find(|(n, _)| n == "hyperlinks").unwrap_or_default();
        assert_eq!(&xml[span], r#"<x:hyperlinks><x:hyperlink ref="A1" r:id="rId2"/></x:hyperlinks>"#);
    }

    #[test]
    fn kept_elements_stand_alone_and_take_new_ids() {
        let ns = vec![("".to_string(), "m".to_string()), ("r".to_string(), REL_NS.to_string()), ("x14".to_string(), "x".to_string())];
        let e = self_contained(r#"<hyperlinks><hyperlink ref="A1" r:id="rId2"/><hyperlink ref="B1" r:id="rId10"/></hyperlinks>"#, &ns);
        assert!(e.starts_with(&format!("<hyperlinks xmlns:r=\"{REL_NS}\">")));
        assert!(!e.contains("xmlns:x14"));
        let p = rel_prefixes(&e, &[]);
        assert_eq!(rel_refs(&e, &p).into_iter().map(|(_, id)| id).collect::<Vec<_>>(), ["rId2", "rId10"]);
        let map = HashMap::from([("rId2".to_string(), "rId10".to_string()), ("rId10".to_string(), "rIdK1".to_string())]);
        let out = remap_ids(&e, &p, &map);
        assert!(out.contains(r#"ref="A1" r:id="rId10""#) && out.contains(r#"ref="B1" r:id="rIdK1""#));
    }

    #[test]
    fn elements_go_where_the_schema_puts_them() {
        let xml = "<worksheet><sheetData/><pageMargins/><extLst><ext uri=\"a\"/></extLst></worksheet>";
        let out = insert_elements(
            xml,
            &SHEET_ORDER,
            &["<hyperlinks/>".into(), "<legacyDrawing/>".into(), "<pageMargins/>".into(), "<extLst><ext uri=\"b\"/></extLst>".into()],
        );
        assert_eq!(out, "<worksheet><sheetData/><hyperlinks/><pageMargins/><legacyDrawing/><extLst><ext uri=\"a\"/><ext uri=\"b\"/></extLst></worksheet>");
    }

    #[test]
    fn x14_rules_are_left_to_wp1() {
        let ext = r#"<extLst><ext uri="{78C0D931}"><x14:conditionalFormattings/></ext><ext uri="{05C60535}"><x14:sparklineGroups/></ext><ext uri="{CCE6A557}"><x14:dataValidations/></ext></extLst>"#;
        assert_eq!(kept_extensions(ext), r#"<ext uri="{05C60535}"><x14:sparklineGroups/></ext>"#);
    }

    #[test]
    fn kept_references_follow_rows() {
        let mut k = SheetKept {
            elements: vec![r#"<hyperlinks><hyperlink ref="A5" r:id="rId1"/></hyperlinks>"#.into(), "<x:ext><xm:sqref>B2:B9 D4</xm:sqref></x:ext>".into()],
            row_levels: vec![(2, 1), (6, 2)],
            ..SheetKept::default()
        };
        k.shift(true, 3, 2, true);
        assert_eq!(k.elements[0], r#"<hyperlinks><hyperlink ref="A7" r:id="rId1"/></hyperlinks>"#);
        assert_eq!(k.elements[1], "<x:ext><xm:sqref>B2:B11 D6</xm:sqref></x:ext>");
        assert_eq!(k.row_levels, [(2, 1), (8, 2)]);
        k.shift(true, 0, 3, false);
        assert_eq!(k.elements[1], "<x:ext><xm:sqref>B1:B8 D3</xm:sqref></x:ext>");
        assert_eq!(k.row_levels, [(5, 2)]);
    }

    #[test]
    fn fresh_names_keep_folder_and_extension() {
        let used: HashSet<String> = ["xl/drawings/drawing1.xml".to_string()].into();
        assert_eq!(fresh_name("xl/drawings/drawing1.xml", &used), "xl/drawings/drawing2.xml");
        assert_eq!(Package::from_path(std::path::Path::new("a.XLSM")), Package::MacroWorkbook);
        assert_eq!(Package::from_content_type(Package::Template.content_type()), Package::Template);
    }
    fn unzip(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..z.len())
            .map(|i| {
                let mut f = z.by_index(i).unwrap();
                let mut b = Vec::new();
                f.read_to_end(&mut b).unwrap();
                (f.name().unwrap().to_string(), b)
            })
            .collect()
    }

    #[test]
    fn saving_as_another_kind_of_package() {
        let mut book = Book::new();
        book.kept.package = Package::MacroWorkbook;
        book.kept.parts.push(("xl/vbaProject.bin".into(), vec![0xD0, 0xCF, 0xFF]));
        book.kept.defaults.push(("bin".into(), "application/vnd.ms-office.vbaProject".into()));
        book.kept.book_rels.push(Rel {
            id: "rId9".into(),
            kind: "http://schemas.microsoft.com/office/2006/relationships/vbaProject".into(),
            target: "xl/vbaProject.bin".into(),
            external: false,
        });
        let as_xlsm = unzip(&super::super::xlsx_write::to_bytes_as(&book, 0, Package::MacroWorkbook).unwrap());
        assert_eq!(as_xlsm.get("xl/vbaProject.bin"), Some(&vec![0xD0, 0xCF, 0xFF]));
        let types = String::from_utf8_lossy(&as_xlsm["[Content_Types].xml"]).into_owned();
        assert!(types.contains(Package::MacroWorkbook.content_type()) && types.contains("Extension=\"bin\""));
        // Saved as .xlsx, the macros are left out.
        let as_xlsx = unzip(&super::super::xlsx_write::to_bytes_as(&book, 0, Package::Workbook).unwrap());
        assert!(!as_xlsx.contains_key("xl/vbaProject.bin"));
        assert!(!String::from_utf8_lossy(&as_xlsx["xl/_rels/workbook.xml.rels"]).contains("vbaProject"));
        assert!(String::from_utf8_lossy(&as_xlsx["[Content_Types].xml"]).contains(Package::Workbook.content_type()));
        // A new workbook saved as a template is marked as one.
        let template = unzip(&super::super::xlsx_write::to_bytes_as(&Book::new(), 0, Package::Template).unwrap());
        assert!(String::from_utf8_lossy(&template["[Content_Types].xml"]).contains(Package::Template.content_type()));
    }
}

