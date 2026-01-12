//! File fidelity: what an .xlsx holds beyond values and formats survives a
//! round trip (WP11).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use aos_core::io::keep::{Package, Visibility};
use aos_core::rich::Script;
use aos_core::{CellRef, FileFormat, Value, open, save};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aos-core-fidelity-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const VBA: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0xFF, 0x00, 0x80, 0x7F];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0xFF, 0x00];

fn theme() -> String {
    let srgb = |n: &str, v: &str| format!("<a:{n}><a:srgbClr val=\"{v}\"/></a:{n}>");
    let mut colours = String::from(r#"<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>"#);
    for (n, v) in [("dk2", "1F497D"), ("lt2", "EEECE1"), ("accent1", "112233"), ("accent2", "445566"), ("accent3", "778899"), ("accent4", "AABBCC"), ("accent5", "DDEEFF"), ("accent6", "102030"), ("hlink", "0000FF"), ("folHlink", "800080")] {
        colours.push_str(&srgb(n, v));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Fidelity"><a:themeElements><a:clrScheme name="Fidelity">{colours}</a:clrScheme></a:themeElements></a:theme>"#
    )
}

/// The parts of a hand-made .xlsm, as Excel lays one out: macros, custom
/// XML, custom properties, a theme of its own, rich text, outline levels,
/// a hidden sheet, a print area, a hyperlink, a background picture, ignored
/// errors and sparklines.
fn parts() -> Vec<(String, Vec<u8>)> {
    let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="application/vnd.ms-office.vbaProject"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.ms-excel.sheet.macroEnabled.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/><Override PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#;
    let pkg = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="{REL}/custom-properties" Target="docProps/custom.xml"/></Relationships>"#
    );
    let book_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="{REL}/theme" Target="theme/theme1.xml"/><Relationship Id="rId4" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rId5" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rId6" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/><Relationship Id="rId7" Type="{REL}/customXml" Target="../customXml/item1.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{REL}"><workbookPr codeName="ThisWorkbook"/><bookViews><workbookView/></bookViews><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Hidden" sheetId="2" state="hidden" r:id="rId2"/></sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="0">Data!$A$1:$C$5</definedName><definedName name="Rate">Data!$A$3</definedName></definedNames><calcPr calcId="191029" iterate="1" iterateCount="50"/></workbook>"#
    );
    let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="2"><numFmt numFmtId="164" formatCode="[$-409]d\-mmm\-yyyy;@"/><numFmt numFmtId="165" formatCode="[$€-407] #,##0.00"/></numFmts><fonts count="2"><font><sz val="10"/><name val="Arial"/></font><font><b/><sz val="10"/><color theme="4" tint="0.39997558519241921"/><name val="Arial"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="164" fontId="1" fillId="0" borderId="0" applyNumberFormat="1"/><xf numFmtId="165" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/></cellXfs></styleSheet>"#;
    let shared = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="2" uniqueCount="2"><si><t>plain</t></si><si><r><t xml:space="preserve">Big </t></r><r><rPr><b/><sz val="14"/><color rgb="FFFF0000"/><rFont val="Arial"/></rPr><t>red</t></r></si></sst>"#;
    let sheet1 = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{REL}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x14ac="http://schemas.microsoft.com/office/spreadsheetml/2009/9/ac" mc:Ignorable="x14ac"><sheetPr codeName="Sheet1"><tabColor theme="5"/></sheetPr><dimension ref="A1:C3"/><sheetViews><sheetView zoomScale="150" workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="12.75" x14ac:dyDescent="0.2"/><cols><col min="2" max="2" width="12" customWidth="1" outlineLevel="1"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>45000</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" s="2"><v>3.5</v></c></row><row r="2" outlineLevel="2"><c r="A2" t="inlineStr"><is><r><t>in</t></r><r><rPr><i/><vertAlign val="superscript"/></rPr><t>line</t></r></is></c></row><row r="3" outlineLevel="1"><c r="A3"><v>1</v></c></row></sheetData><hyperlinks><hyperlink ref="A3" r:id="rId1" display="Example"/></hyperlinks><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><ignoredErrors><ignoredError sqref="A3" numberStoredAsText="1"/></ignoredErrors><picture r:id="rId2"/><extLst><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:sparklineGroups xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:sparklineGroup><x14:sparklines><x14:sparkline><xm:f>Data!A1:C1</xm:f><xm:sqref>D1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst></worksheet>"#
    );
    let sheet1_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/hyperlink" Target="https://example.com/a?b=1&amp;c=2" TargetMode="External"/><Relationship Id="rId2" Type="{REL}/image" Target="../media/image1.png"/></Relationships>"#
    );
    let sheet2 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData></worksheet>"#;
    let item_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/customXmlProps" Target="itemProps1.xml"/></Relationships>"#
    );
    let core = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Fidelity</dc:title><dc:creator>Someone</dc:creator><dcterms:modified xsi:type="dcterms:W3CDTF">2001-01-01T00:00:00Z</dcterms:modified></cp:coreProperties>"#;
    let custom = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="Client"><vt:lpwstr>Acme</vt:lpwstr></property></Properties>"#;
    let item = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?><b:Sources xmlns:b="http://schemas.openxmlformats.org/officeDocument/2006/bibliography" SelectedStyle="/APA.XSL"/>"#;
    let props = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?><ds:datastoreItem ds:itemID="{8D2F2FCE-1AB8-4B32-8B6B-2C5CA4B1F0F3}" xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"><ds:schemaRefs/></ds:datastoreItem>"#;
    vec![
        ("[Content_Types].xml".into(), ct.as_bytes().to_vec()),
        ("_rels/.rels".into(), pkg.into_bytes()),
        ("xl/workbook.xml".into(), workbook.into_bytes()),
        ("xl/_rels/workbook.xml.rels".into(), book_rels.into_bytes()),
        ("xl/theme/theme1.xml".into(), theme().into_bytes()),
        ("xl/styles.xml".into(), styles.as_bytes().to_vec()),
        ("xl/sharedStrings.xml".into(), shared.as_bytes().to_vec()),
        ("xl/worksheets/sheet1.xml".into(), sheet1.into_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels".into(), sheet1_rels.into_bytes()),
        ("xl/worksheets/sheet2.xml".into(), sheet2.as_bytes().to_vec()),
        ("xl/vbaProject.bin".into(), VBA.to_vec()),
        ("xl/media/image1.png".into(), PNG.to_vec()),
        ("customXml/item1.xml".into(), item.as_bytes().to_vec()),
        ("customXml/_rels/item1.xml.rels".into(), item_rels.into_bytes()),
        ("customXml/itemProps1.xml".into(), props.as_bytes().to_vec()),
        ("docProps/core.xml".into(), core.as_bytes().to_vec()),
        ("docProps/custom.xml".into(), custom.as_bytes().to_vec()),
    ]
}

fn write_zip(path: &Path, files: &[(String, Vec<u8>)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data) in files {
        z.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

fn read_zip(path: &Path) -> HashMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut out = HashMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        out.insert(f.name().unwrap().to_string(), data);
    }
    out
}

fn text(files: &HashMap<String, Vec<u8>>, name: &str) -> String {
    String::from_utf8(files.get(name).cloned().unwrap_or_default()).unwrap()
}

#[test]
fn what_the_model_reads() {
    let d = dir("read");
    let path = d.join("book.xlsm");
    write_zip(&path, &parts());
    let b = open(&path).unwrap();
    assert_eq!(b.kept().package, Package::MacroWorkbook);
    assert_eq!(b.kept().vba_name.as_deref(), Some("ThisWorkbook"));
    // Font 0 is Arial 10: the default font, and a default size kept apart.
    assert_eq!(b.default_font(), "Arial");
    assert_eq!(b.kept().default_size, Some(10.0));
    assert_eq!(b.style_at(0, at("C1")).size, Some(10.0));
    // Number formats with a locale and a currency, as written.
    assert_eq!(b.style_at(0, at("A1")).num_fmt, "[$-409]d\\-mmm\\-yyyy;@");
    assert_eq!(b.style_at(0, at("C1")).num_fmt, "[$€-407] #,##0.00");
    // Theme colours come from the file's own theme, tinted.
    let c = b.style_at(0, at("A1")).color.unwrap();
    assert!(c >> 16 < (c >> 8) & 255 && (c >> 8) & 255 < c & 255, "{c:06X} is not a tint of 112233");
    assert_eq!(b.sheet(0).tab_color, Some(0x445566));
    // Rich text, shared and inline.
    assert_eq!(b.value(0, at("B1")), &Value::Text("Big red".into()));
    let runs = &b.sheet(0).get(at("B1")).unwrap().rich.as_ref().unwrap().runs;
    assert_eq!(runs.len(), 2);
    assert!(runs[0].font.is_none());
    let red = runs[1].font.as_ref().unwrap();
    assert!(red.bold && red.size == Some(14.0) && red.color == Some(0xFF0000) && red.name.is_none());
    let inline = &b.sheet(0).get(at("A2")).unwrap().rich.as_ref().unwrap().runs;
    assert_eq!(b.value(0, at("A2")), &Value::Text("inline".into()));
    assert_eq!(inline[1].font.as_ref().unwrap().script, Script::Superscript);
    // Sheet settings.
    let s = b.sheet(0);
    assert_eq!(s.kept.zoom, Some(150));
    assert_eq!(s.kept.vba_name.as_deref(), Some("Sheet1"));
    assert_eq!(s.kept.row_levels, [(1, 2), (2, 1)]);
    assert_eq!(s.kept.col_levels, [(1, 1)]);
    assert_eq!(s.kept.names, [("_xlnm.Print_Area".to_string(), "Data!$A$1:$C$5".to_string())]);
    assert_eq!(b.sheet(1).kept.visibility, Visibility::Hidden);
    assert_eq!(b.names().len(), 1);
    // The one thing saving changes: the theme colour is written as the colour
    // it is now.
    let lost = aos_core::io::dropped_features(&b);
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].starts_with("Theme colours"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn nothing_lost_on_a_round_trip() {
    let d = dir("keep");
    let path = d.join("book.xlsm");
    let source = parts();
    write_zip(&path, &source);
    let b = open(&path).unwrap();
    let out = d.join("again.xlsm");
    save(&b, &out, FileFormat::Xlsx, 0).unwrap();
    let files = read_zip(&out);

    // Every part nothing here models comes back byte for byte.
    for name in ["xl/vbaProject.bin", "xl/media/image1.png", "customXml/item1.xml", "customXml/_rels/item1.xml.rels", "customXml/itemProps1.xml", "docProps/custom.xml", "xl/theme/theme1.xml"] {
        let want = &source.iter().find(|(n, _)| n == name).unwrap().1;
        assert_eq!(files.get(name), Some(want), "{name} changed");
    }
    // The document properties keep the title and author, with this save's time.
    let core = text(&files, "docProps/core.xml");
    assert!(core.contains("<dc:title>Fidelity</dc:title>") && core.contains("Someone") && !core.contains("2001-01-01"));

    let types = text(&files, "[Content_Types].xml");
    assert!(types.contains("application/vnd.ms-excel.sheet.macroEnabled.main+xml"));
    assert!(!types.contains("spreadsheetml.sheet.main+xml"));
    assert!(types.contains("PartName=\"/customXml/itemProps1.xml\"") && types.contains("PartName=\"/docProps/custom.xml\""));
    assert!(types.contains("Extension=\"bin\"") && types.contains("Extension=\"png\""));

    let wb = text(&files, "xl/workbook.xml");
    assert!(wb.contains("codeName=\"ThisWorkbook\""));
    assert!(wb.contains("<definedName name=\"_xlnm.Print_Area\" localSheetId=\"0\">Data!$A$1:$C$5</definedName>"));
    assert!(wb.contains("iterate=\"1\"") && wb.contains("iterateCount=\"50\""));
    assert!(wb.contains("state=\"hidden\""));
    let wb_rels = text(&files, "xl/_rels/workbook.xml.rels");
    assert!(wb_rels.contains("Target=\"/xl/vbaProject.bin\"") && wb_rels.contains("Target=\"/customXml/item1.xml\""));
    assert!(text(&files, "_rels/.rels").contains("Target=\"/docProps/custom.xml\""));

    // The kept worksheet elements, in schema order, with their relationships.
    let ws = text(&files, "xl/worksheets/sheet1.xml");
    let pos = |s: &str| ws.find(s).unwrap_or_else(|| panic!("{s} missing from {ws}"));
    assert!(pos("<hyperlink ") < pos("<pageMargins") && pos("<pageMargins") < pos("<ignoredErrors") && pos("<ignoredErrors") < pos("<picture ") && pos("<picture ") < pos("<extLst"));
    assert!(ws.contains("<xm:f>Data!A1:C1</xm:f>") && ws.contains("zoomScale=\"150\"") && ws.contains("codeName=\"Sheet1\""));
    assert!(ws.contains("outlineLevel=\"2\""));
    let ws_rels = text(&files, "xl/worksheets/_rels/sheet1.xml.rels");
    assert!(ws_rels.contains("https://example.com/a?b=1&amp;c=2") && ws_rels.contains("TargetMode=\"External\""));
    assert!(ws_rels.contains("Target=\"/xl/media/image1.png\""));
    let styles = text(&files, "xl/styles.xml");
    assert!(styles.contains("<font><sz val=\"10\"/>") && styles.contains("<name val=\"Arial\"/>"), "{styles}");

    // A second round trip reads the same and keeps the same.
    let again = open(&out).unwrap();
    assert_eq!(again.sheet(0).get(at("B1")).unwrap().rich, b.sheet(0).get(at("B1")).unwrap().rich);
    assert_eq!(again.sheet(0).get(at("A2")).unwrap().rich, b.sheet(0).get(at("A2")).unwrap().rich);
    assert_eq!(again.sheet(0).kept.row_levels, b.sheet(0).kept.row_levels);
    assert_eq!(again.sheet(0).kept.zoom, Some(150));
    assert_eq!(again.sheet(1).kept.visibility, Visibility::Hidden);
    assert_eq!(again.style_at(0, at("C1")).num_fmt, "[$€-407] #,##0.00");
    assert_eq!(again.style_at(0, at("A1")).color, b.style_at(0, at("A1")).color);
    assert_eq!(again.kept().default_size, Some(10.0));
    let out2 = d.join("third.xlsm");
    save(&again, &out2, FileFormat::Xlsx, 0).unwrap();
    let third = read_zip(&out2);
    for name in ["xl/vbaProject.bin", "xl/media/image1.png", "customXml/itemProps1.xml", "docProps/custom.xml", "xl/theme/theme1.xml"] {
        assert_eq!(third.get(name), files.get(name), "{name} changed on the second save");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn what_saving_would_lose_is_listed() {
    let d = dir("lost");
    let path = d.join("book.xlsx");
    let mut files = parts();
    for (name, data) in files.iter_mut() {
        if name == "xl/styles.xml" {
            *data = String::from_utf8(data.clone())
                .unwrap()
                .replace("<fill><patternFill patternType=\"gray125\"/></fill>", "<fill><patternFill patternType=\"gray125\"/></fill><fill><gradientFill degree=\"90\"><stop position=\"0\"><color rgb=\"FF000000\"/></stop></gradientFill></fill>")
                .replace("<fills count=\"2\">", "<fills count=\"3\">")
                .replace("<xf numFmtId=\"165\" fontId=\"0\" fillId=\"0\"", "<xf numFmtId=\"165\" fontId=\"0\" fillId=\"2\"")
                .into_bytes();
        }
        if name == "xl/_rels/workbook.xml.rels" {
            *data = String::from_utf8(data.clone())
                .unwrap()
                .replace("</Relationships>", &format!("<Relationship Id=\"rId9\" Type=\"{REL}/chartsheet\" Target=\"chartsheets/sheet1.xml\"/></Relationships>"))
                .into_bytes();
        }
    }
    write_zip(&path, &files);
    let b = open(&path).unwrap();
    let lost = aos_core::io::dropped_features(&b);
    assert!(lost.iter().any(|l| l == "Gradient fills"), "{lost:?}");
    assert!(lost.iter().any(|l| l == "Chart sheets"), "{lost:?}");
    assert!(lost.iter().any(|l| l.starts_with("Theme colours")), "{lost:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn ods_keeps_fonts_and_rich_text() {
    let d = dir("ods");
    let src = d.join("book.xlsm");
    write_zip(&src, &parts());
    let b = open(&src).unwrap();
    let path = d.join("book.ods");
    save(&b, &path, FileFormat::Ods, 0).unwrap();
    let files = read_zip(&path);
    let content = text(&files, "content.xml");
    assert!(content.contains("<style:font-face style:name=\"Arial\""));
    assert!(text(&files, "styles.xml").contains("style:font-name=\"Arial\" fo:font-size=\"11pt\""));
    assert!(content.contains("Big <text:span text:style-name=\"T1\">red</text:span>"));
    assert!(content.contains("fo:font-size=\"14pt\" fo:font-weight=\"bold\" fo:color=\"#ff0000\""));
    assert!(content.contains("table:display=\"false\""));
    let r = open(&path).unwrap();
    assert_eq!(r.value(0, at("B1")), &Value::Text("Big red".into()));
    assert_eq!(r.sheet(1).name, "Hidden");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn csv_in_japanese_and_with_a_byte_order_mark() {
    let d = dir("csv");
    let path = d.join("names.csv");
    // "名前,カナ / 東京,トウキョウ" in Shift_JIS.
    let sjis: &[u8] = &[0x96, 0xBC, 0x91, 0x4F, b',', 0x83, 0x4A, 0x83, 0x69, b'\r', b'\n', 0x93, 0x8C, 0x8B, 0x9E, b',', 0x83, 0x67, 0x83, 0x45, 0x83, 0x4C, 0x83, 0x87, 0x83, 0x45, b'\r', b'\n'];
    std::fs::write(&path, sjis).unwrap();
    let b = open(&path).unwrap();
    assert_eq!(b.value(0, at("A2")), &Value::Text("東京".into()));
    assert_eq!(b.value(0, at("B2")), &Value::Text("トウキョウ".into()));
    let out = d.join("out.csv");
    save(&b, &out, FileFormat::Csv, 0).unwrap();
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
    assert_eq!(open(&out).unwrap().value(0, at("B2")), &Value::Text("トウキョウ".into()));
    let _ = std::fs::remove_dir_all(&d);
}
