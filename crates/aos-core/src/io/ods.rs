//! OpenDocument spreadsheets: converting formulas between OpenFormula and
//! Excel syntax, and writing an .ods with the values, formulas, fonts (by
//! name, size, emphasis and colour), fills, borders, alignment, rich text,
//! merged cells, column widths, row heights and hidden rows, columns and
//! sheets. Number formats are written as the text they show, beside the
//! value. Reading goes through calamine, in `super::calamine`.

use std::io::{Cursor, Write};

use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use super::keep::Visibility;
use super::xml::esc;
use crate::addr::{CellRef, col_name};
use crate::book::Book;
use crate::formula::eval::number_text;
use crate::formula::lexer::{AreaKind, Pt, Tok, tokenize};
use crate::rich::{RichText, RunFont, Script};
use crate::style::{Border, BorderStyle, HAlign, Rgb, Style, StyleId, VAlign};
use crate::value::Value;

/// OpenFormula ("of:=SUM([.A1:.B2];['Sheet 2'.C3])") to Excel syntax
/// ("SUM(A1:B2,'Sheet 2'!C3)"), without the leading "=".
pub(crate) fn from_openformula(f: &str) -> String {
    let body = f.trim();
    let body = body.strip_prefix("of:").or_else(|| body.strip_prefix("oooc:")).unwrap_or(body);
    let body = body.strip_prefix('=').unwrap_or(body);
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(d) = chars.next() {
                    out.push(d);
                    if d == '"' {
                        if chars.peek() == Some(&'"') {
                            out.push('"');
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
            }
            '[' => {
                let mut inner = String::new();
                let mut quoted = false;
                for d in chars.by_ref() {
                    if d == '\'' {
                        quoted = !quoted;
                    }
                    if d == ']' && !quoted {
                        break;
                    }
                    inner.push(d);
                }
                out.push_str(&ods_ref(&inner));
            }
            ';' => out.push(','),
            _ => out.push(c),
        }
    }
    out
}

/// One bracketed OpenFormula reference, "$Sheet1.A1:.B2" or ".A1", in Excel
/// syntax.
fn ods_ref(inner: &str) -> String {
    // Split at the ':' that is not inside a quoted sheet name.
    let mut quoted = false;
    let mut split = None;
    for (i, c) in inner.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ':' if !quoted => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (a, b) = match split {
        Some(i) => (&inner[..i], Some(&inner[i + 1..])),
        None => (inner, None),
    };
    let part = |p: &str| -> (Option<String>, String) {
        let p = p.trim();
        let mut quoted = false;
        let mut dot = None;
        for (i, c) in p.char_indices() {
            match c {
                '\'' => quoted = !quoted,
                '.' if !quoted => dot = Some(i),
                _ => {}
            }
        }
        match dot {
            Some(i) => {
                let sheet = p[..i].trim_start_matches('$');
                let sheet = if sheet.starts_with('\'') && sheet.ends_with('\'') && sheet.len() >= 2 {
                    sheet[1..sheet.len() - 1].replace("''", "'")
                } else {
                    sheet.to_string()
                };
                ((!sheet.is_empty()).then_some(sheet), p[i + 1..].to_string())
            }
            None => (None, p.to_string()),
        }
    };
    let (sheet, cell_a) = part(a);
    let prefix = sheet.as_deref().map(crate::formula::lexer::sheet_prefix).unwrap_or_default();
    match b {
        Some(b) => format!("{prefix}{cell_a}:{}", part(b).1),
        None => format!("{prefix}{cell_a}"),
    }
}

fn pt_text(p: &Pt) -> String {
    format!("{}{}{}{}", if p.col_abs { "$" } else { "" }, col_name(p.col), if p.row_abs { "$" } else { "" }, p.row + 1)
}

/// Excel syntax to OpenFormula, with the "of:=" prefix.
pub(crate) fn to_openformula(src: &str) -> String {
    let Ok(tokens) = tokenize(src) else {
        return format!("of:={src}");
    };
    let mut out = String::from("of:=");
    let mut last = 0;
    for t in &tokens {
        let text = match &t.tok {
            Tok::Ref(sheet, area) => {
                let sheet = sheet.as_ref().map(|s| format!("${}", quote_ods(s))).unwrap_or_default();
                let mut a = area.a;
                let mut b = area.b;
                // Whole columns and rows are written as full cell ranges, the
                // form every OpenFormula reader accepts.
                match area.kind {
                    AreaKind::Cols => {
                        a.row_abs = true;
                        b.row_abs = true;
                    }
                    AreaKind::Rows => {
                        a.col_abs = true;
                        b.col_abs = true;
                    }
                    _ => {}
                }
                if area.kind == AreaKind::Cell {
                    format!("[{sheet}.{}]", pt_text(&a))
                } else {
                    format!("[{sheet}.{}:.{}]", pt_text(&a), pt_text(&b))
                }
            }
            Tok::Comma => ";".to_string(),
            _ => continue,
        };
        out.push_str(&src[last..t.span.start]);
        out.push_str(&text);
        last = t.span.end;
    }
    out.push_str(&src[last..]);
    out
}

fn quote_ods(sheet: &str) -> String {
    if sheet.chars().all(|c| c.is_alphanumeric() || c == '_') { sheet.to_string() } else { format!("'{}'", sheet.replace('\'', "''")) }
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">
 <manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
 <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
 <manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
</manifest:manifest>
"#;

const NS: &str = concat!(
    r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" "#,
    r#"xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" "#,
    r#"xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" "#,
    r#"xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" "#,
    r#"xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" "#,
    r#"xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" "#,
    r#"xmlns:number="urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0" "#,
    r#"xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" "#,
    r#"office:version="1.3""#
);

/// Serialise a book as .ods bytes. The mimetype entry goes first and
/// uncompressed, which is how other applications recognise the file.
pub(crate) fn to_bytes(book: &Book) -> Result<Vec<u8>, String> {
    let err = |e: zip::result::ZipError| format!("Could not write the .ods file: {e}");
    let io = |e: std::io::Error| format!("Could not write the .ods file: {e}");
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    z.start_file("mimetype", stored).map_err(err)?;
    z.write_all(b"application/vnd.oasis.opendocument.spreadsheet").map_err(io)?;
    z.start_file("META-INF/manifest.xml", deflated).map_err(err)?;
    z.write_all(MANIFEST.as_bytes()).map_err(io)?;
    z.start_file("styles.xml", deflated).map_err(err)?;
    z.write_all(styles(book).as_bytes()).map_err(io)?;
    z.start_file("content.xml", deflated).map_err(err)?;
    z.write_all(content(book).as_bytes()).map_err(io)?;
    Ok(z.finish().map_err(err)?.into_inner())
}

/// Every font the book uses, the default first, as font-face declarations.
fn font_faces(book: &Book, fonts: &[String]) -> String {
    let mut x = String::from("<office:font-face-decls>");
    for f in std::iter::once(book.default_font()).chain(fonts.iter().map(String::as_str).filter(|f| *f != book.default_font())) {
        x.push_str(&format!("<style:font-face style:name=\"{0}\" svg:font-family=\"&apos;{0}&apos;\"/>", esc(f)));
    }
    x.push_str("</office:font-face-decls>\n");
    x
}

/// styles.xml: the font faces and the default cell style, in the
/// workbook's default font at 11 points.
fn styles(book: &Book) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NS}>\n{}<office:styles>\n<style:default-style style:family=\"table-cell\"><style:text-properties style:font-name=\"{}\" fo:font-size=\"11pt\"/></style:default-style>\n</office:styles>\n</office:document-styles>\n",
        font_faces(book, &[]),
        esc(book.default_font())
    )
}

fn hex(c: Rgb) -> String {
    format!("#{:06x}", c & 0xFF_FFFF)
}

fn border(b: &Border) -> Option<String> {
    let (width, line) = match b.style {
        BorderStyle::None => return None,
        BorderStyle::Hair => ("0.5pt", "solid"),
        BorderStyle::Thin => ("0.75pt", "solid"),
        BorderStyle::Medium => ("1.75pt", "solid"),
        BorderStyle::Thick => ("2.5pt", "solid"),
        BorderStyle::Dashed => ("0.75pt", "dashed"),
        BorderStyle::Dotted => ("0.75pt", "dotted"),
        BorderStyle::Double => ("2.25pt", "double"),
    };
    Some(format!("{width} {line} {}", hex(b.color.unwrap_or(0))))
}

/// The text properties of a font: name, size, emphasis and colour.
fn text_properties(font: Option<&str>, size: Option<f32>, st: &Style) -> String {
    let mut t = String::new();
    if let Some(f) = font {
        t.push_str(&format!(" style:font-name=\"{}\"", esc(f)));
    }
    if let Some(z) = size {
        t.push_str(&format!(" fo:font-size=\"{z}pt\""));
    }
    if st.bold {
        t.push_str(" fo:font-weight=\"bold\"");
    }
    if st.italic {
        t.push_str(" fo:font-style=\"italic\"");
    }
    if st.underline {
        t.push_str(" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"");
    }
    if st.strike {
        t.push_str(" style:text-line-through-style=\"solid\"");
    }
    if let Some(c) = st.color {
        t.push_str(&format!(" fo:color=\"{}\"", hex(c)));
    }
    t
}

/// An automatic cell style for one of the book's styles: font, fill,
/// borders, alignment and wrapping.
fn cell_style(name: &str, st: &Style) -> String {
    let mut cell = String::new();
    if let Some(f) = st.fill {
        cell.push_str(&format!(" fo:background-color=\"{}\"", hex(f)));
    }
    if st.wrap {
        cell.push_str(" fo:wrap-option=\"wrap\"");
    }
    cell.push_str(match st.v_align {
        VAlign::Top => " style:vertical-align=\"top\"",
        VAlign::Center => " style:vertical-align=\"middle\"",
        VAlign::Bottom => "",
    });
    let b = &st.borders;
    for (side, border) in [("left", &b.left), ("right", &b.right), ("top", &b.top), ("bottom", &b.bottom)] {
        if let Some(v) = self::border(border) {
            cell.push_str(&format!(" fo:border-{side}=\"{v}\""));
        }
    }
    let mut para = match st.h_align {
        HAlign::Left => " fo:text-align=\"start\"".to_string(),
        HAlign::Center | HAlign::CenterAcross => " fo:text-align=\"center\"".to_string(),
        HAlign::Right => " fo:text-align=\"end\"".to_string(),
        HAlign::Justify => " fo:text-align=\"justify\"".to_string(),
        HAlign::General | HAlign::Fill => String::new(),
    };
    if st.indent > 0 {
        // Excel indents by about three characters of the default font.
        para.push_str(&format!(" fo:margin-left=\"{:.3}in\"", st.indent as f64 * 0.125));
    }
    let text = text_properties(st.font.as_deref(), st.size, st);
    let mut x = format!("<style:style style:name=\"{name}\" style:family=\"table-cell\">");
    if !cell.is_empty() {
        x.push_str(&format!("<style:table-cell-properties{cell}/>"));
    }
    if !para.is_empty() {
        x.push_str(&format!("<style:paragraph-properties{para}/>"));
    }
    if !text.is_empty() {
        x.push_str(&format!("<style:text-properties{text}/>"));
    }
    x.push_str("</style:style>\n");
    x
}

/// Every rich text run's font, each once, as automatic text styles; the
/// index of each is its name, `T0`, `T1`, ...
fn run_fonts(book: &Book) -> Vec<RunFont> {
    let mut out: Vec<RunFont> = Vec::new();
    for s in book.sheets() {
        for (_, cell) in s.all_cells() {
            for f in cell.rich.iter().flat_map(|r| r.runs.iter()).filter_map(|r| r.font.as_ref()) {
                if !out.contains(f) {
                    out.push(f.clone());
                }
            }
        }
    }
    out
}

/// A cell's text as paragraphs, or for rich text as spans in the run
/// fonts, with line breaks kept.
fn cell_text(text: &str, rich: Option<&RichText>, runs: &[RunFont]) -> String {
    let lines = |t: &str| t.split('\n').map(esc).collect::<Vec<_>>().join("<text:line-break/>");
    match rich.filter(|r| r.matches(text)) {
        Some(r) => {
            let mut x = String::from("<text:p>");
            for run in &r.runs {
                match run.font.as_ref().and_then(|f| runs.iter().position(|k| k == f)) {
                    Some(i) => x.push_str(&format!("<text:span text:style-name=\"T{i}\">{}</text:span>", lines(&run.text))),
                    None => x.push_str(&lines(&run.text)),
                }
            }
            x.push_str("</text:p>");
            x
        }
        None => text.split('\n').map(|l| format!("<text:p>{}</text:p>", esc(l))).collect(),
    }
}

fn content(book: &Book) -> String {
    let mut x = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NS}>\n");
    // The fonts the cells and runs use.
    let runs = run_fonts(book);
    let mut used: Vec<StyleId> = Vec::new();
    let mut fonts: Vec<String> = Vec::new();
    for s in book.sheets() {
        for (_, cell) in s.all_cells() {
            if cell.style != StyleId(0) && !used.contains(&cell.style) {
                used.push(cell.style);
            }
        }
    }
    for f in used.iter().filter_map(|id| book.style_of(*id).font.clone()).chain(runs.iter().filter_map(|r| r.name.clone())) {
        if !fonts.contains(&f) {
            fonts.push(f);
        }
    }
    x.push_str(&font_faces(book, &fonts));
    // Automatic styles: one per column width and row height, one per cell
    // style in use, one per run font, and one for hidden sheets.
    let mut widths: Vec<u32> = Vec::new();
    let mut heights: Vec<u32> = Vec::new();
    for s in book.sheets() {
        for w in std::iter::once(s.cols.default_size()).chain(s.cols.custom_sizes().map(|(_, w)| w)) {
            let w = w.round() as u32;
            if !widths.contains(&w) {
                widths.push(w);
            }
        }
        for h in std::iter::once(s.rows.default_size()).chain(s.rows.custom_sizes().map(|(_, h)| h)) {
            let h = h.round() as u32;
            if !heights.contains(&h) {
                heights.push(h);
            }
        }
    }
    x.push_str("<office:automatic-styles>\n");
    for w in &widths {
        // 96 pixels to the inch.
        x.push_str(&format!(
            "<style:style style:name=\"co{w}\" style:family=\"table-column\"><style:table-column-properties style:column-width=\"{:.3}in\"/></style:style>\n",
            *w as f64 / 96.0
        ));
    }
    for h in &heights {
        x.push_str(&format!(
            "<style:style style:name=\"ro{h}\" style:family=\"table-row\"><style:table-row-properties style:row-height=\"{:.3}in\" style:use-optimal-row-height=\"false\"/></style:style>\n",
            *h as f64 / 96.0
        ));
    }
    for id in &used {
        x.push_str(&cell_style(&format!("ce{}", id.0), book.style_of(*id)));
    }
    for (i, f) in runs.iter().enumerate() {
        let st = Style { bold: f.bold, italic: f.italic, underline: f.underline, strike: f.strike, color: f.color, ..Style::default() };
        let mut t = text_properties(f.name.as_deref(), f.size, &st);
        match f.script {
            Script::Superscript => t.push_str(" style:text-position=\"super 58%\""),
            Script::Subscript => t.push_str(" style:text-position=\"sub 58%\""),
            Script::Baseline => {}
        }
        x.push_str(&format!("<style:style style:name=\"T{i}\" style:family=\"text\"><style:text-properties{t}/></style:style>\n"));
    }
    x.push_str("<style:style style:name=\"taHidden\" style:family=\"table\"><style:table-properties table:display=\"false\"/></style:style>\n");
    x.push_str("</office:automatic-styles>\n<office:body><office:spreadsheet>\n");
    for (si, s) in book.sheets().iter().enumerate() {
        let hidden = if s.kept.visibility == Visibility::Visible { "" } else { " table:style-name=\"taHidden\"" };
        x.push_str(&format!("<table:table table:name=\"{}\"{hidden}>\n", esc(&s.name)));
        // The cells, the merges and the rows sized or hidden.
        let used = s.used_range();
        let mut last_col = used.map(|u| u.end.col).unwrap_or(0);
        let mut last_row = used.map(|u| u.end.row);
        for m in &s.merges {
            last_col = last_col.max(m.end.col);
            last_row = Some(last_row.map_or(m.end.row, |r| r.max(m.end.row)));
        }
        for r in s.rows.custom_sizes().map(|(r, _)| r).chain(s.rows.hidden()) {
            last_row = Some(last_row.map_or(r, |l| l.max(r)));
        }
        for c in 0..=last_col {
            let w = s.cols.custom_size(c).unwrap_or(s.cols.default_size()).round() as u32;
            let vis = if s.cols.is_hidden(c) { " table:visibility=\"collapse\"" } else { "" };
            x.push_str(&format!("<table:table-column table:style-name=\"co{w}\"{vis}/>\n"));
        }
        for r in 0..=last_row.unwrap_or(0) {
            let h = s.rows.custom_size(r).unwrap_or(s.rows.default_size()).round() as u32;
            let vis = if s.rows.is_hidden(r) { " table:visibility=\"collapse\"" } else { "" };
            x.push_str(&format!("<table:table-row table:style-name=\"ro{h}\"{vis}>"));
            let mut blanks = 0;
            let flush = |x: &mut String, blanks: &mut u32| {
                if *blanks > 0 {
                    x.push_str(&format!("<table:table-cell table:number-columns-repeated=\"{blanks}\"/>"));
                    *blanks = 0;
                }
            };
            for c in 0..=last_col {
                let at = CellRef::new(r, c);
                let merge = s.merge_at(at);
                if merge.is_some_and(|m| m.start != at) {
                    flush(&mut x, &mut blanks);
                    x.push_str("<table:covered-table-cell/>");
                    continue;
                }
                let spans = merge
                    .map(|m| format!(" table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{}\"", m.cols(), m.rows()))
                    .unwrap_or_default();
                let Some(cell) = s.get(at).filter(|cl| !cl.is_blank() || cl.style != StyleId(0)) else {
                    if spans.is_empty() {
                        blanks += 1;
                    } else {
                        flush(&mut x, &mut blanks);
                        x.push_str(&format!("<table:table-cell{spans}/>"));
                    }
                    continue;
                };
                flush(&mut x, &mut blanks);
                let style = if cell.style == StyleId(0) { String::new() } else { format!(" table:style-name=\"ce{}\"", cell.style.0) };
                let formula = cell.formula.as_ref().map(|f| format!(" table:formula=\"{}\"", esc(&to_openformula(f)))).unwrap_or_default();
                let shown = book.view(si, at).text;
                let (attrs, text) = match &cell.value {
                    Value::Number(n) => (format!(" office:value-type=\"float\" office:value=\"{}\"", number_text(*n)), cell_text(&shown, None, &runs)),
                    Value::Bool(b) => (format!(" office:value-type=\"boolean\" office:boolean-value=\"{b}\""), cell_text(&shown, None, &runs)),
                    Value::Text(t) => (" office:value-type=\"string\"".to_string(), cell_text(t, cell.rich.as_deref(), &runs)),
                    Value::Error(e) => (" office:value-type=\"string\"".to_string(), cell_text(e.as_str(), None, &runs)),
                    Value::Empty => (String::new(), String::new()),
                };
                x.push_str(&format!("<table:table-cell{style}{spans}{formula}{attrs}>{text}</table:table-cell>"));
            }
            x.push_str("</table:table-row>\n");
        }
        x.push_str("</table:table>\n");
    }
    x.push_str("</office:spreadsheet></office:body></office:document-content>\n");
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openformula_both_ways() {
        assert_eq!(from_openformula("of:=SUM([.A1:.B2];['Sheet 2'.C3])"), "SUM(A1:B2,'Sheet 2'!C3)");
        assert_eq!(from_openformula("of:=[$Data.$A$1]&\"a;[b]\""), "Data!$A$1&\"a;[b]\"");
        assert_eq!(to_openformula("SUM(A1:B2,'Sheet 2'!C3)"), "of:=SUM([.A1:.B2];[$'Sheet 2'.C3])");
        assert_eq!(from_openformula(&to_openformula("IF(Data!$A$1>1,\"x,y\",B:B)")), "IF(Data!$A$1>1,\"x,y\",B$1:B$1048576)");
    }
}
