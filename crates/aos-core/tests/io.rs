//! File round trips and PDF output.

use std::path::PathBuf;

use aos_core::{Book, BorderStyle, CellRef, FileFormat, HAlign, PrintSetup, Range, Value, VAlign, open, save};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn rng(a1: &str) -> Range {
    Range::parse(a1).unwrap()
}

/// A fresh directory under the system temp dir for one test.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aos-core-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sample() -> Book {
    let mut b = Book::new();
    let rows = [
        ["Item", "Qty", "Price", "Total"],
        ["Tea", "2", "3.5", "=B2*C2"],
        ["Cake \"slice\"", "1", "4.25", "=B3*C3"],
        ["", "", "Sum", "=SUM(D2:D3)"],
    ];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    b.set_input(0, at("A6"), "3/5/2024").unwrap();
    b.set_input(0, at("B6"), "12.5%").unwrap();
    b.set_input(0, at("C6"), "TRUE").unwrap();
    b.set_input(0, at("D6"), "=XLOOKUP(\"Tea\",A2:A3,D2:D3)").unwrap();
    b.set_input(0, at("A7"), "line one\nline two").unwrap();
    b.apply_style(0, &[rng("A1:D1")], &|s| {
        s.bold = true;
        s.fill = Some(0x2F5F5F);
        s.color = Some(0xFFFFFF);
        s.h_align = HAlign::Center;
        s.borders.bottom.style = BorderStyle::Medium;
        s.borders.bottom.color = Some(0x112233);
    });
    b.apply_style(0, &[rng("C2:D4")], &|s| s.num_fmt = "$#,##0.00".into());
    b.apply_style(0, &[rng("A7")], &|s| {
        s.wrap = true;
        s.italic = true;
        s.underline = true;
        s.strike = true;
        s.v_align = VAlign::Top;
        s.size = Some(14.0);
        s.font = Some("Arial".into());
    });
    b.set_col_width(0, 0, 0, 150.0);
    b.set_row_height(0, 6, 6, 40.0);
    b.set_hidden(0, true, 9, 9, true);
    b.set_hidden(0, false, 5, 5, true);
    b.merge(0, rng("A9:B9"));
    b.set_freeze(0, Some(at("A2")));
    b.set_filter(0, Some(rng("A1:D3")));
    b.set_gridlines(0, false);
    b.set_tab_color(0, Some(0xFF8800));
    let s2 = b.add_sheet(1);
    b.rename_sheet(s2, "Other Sheet").unwrap();
    b.set_input(s2, at("A1"), "='Sheet1'!D4*2").unwrap();
    b.define_name("Prices", "Sheet1!$C$2:$C$3").unwrap();
    b.set_input(s2, at("A2"), "=SUM(Prices)").unwrap();
    b
}

#[test]
fn xlsx_round_trip_keeps_values_formulas_and_styles() {
    let d = dir("xlsx");
    let path = d.join("book.xlsx");
    let b = sample();
    save(&b, &path, FileFormat::Xlsx, 0).unwrap();
    let r = open(&path).unwrap();
    assert_eq!(r.sheets().len(), 2);
    assert_eq!(r.sheet(1).name, "Other Sheet");
    for a in ["A1", "B2", "C3", "D2", "D4", "A6", "B6", "C6", "D6", "A7"] {
        assert_eq!(r.value(0, at(a)), b.value(0, at(a)), "{a}");
        assert_eq!(r.view(0, at(a)).text, b.view(0, at(a)).text, "{a}");
    }
    assert_eq!(r.input_text(0, at("D4")), "=SUM(D2:D3)");
    assert_eq!(r.input_text(0, at("D6")), "=XLOOKUP(\"Tea\",A2:A3,D2:D3)");
    assert_eq!(r.value(1, at("A1")), &Value::Number(22.5));
    assert_eq!(r.value(1, at("A2")), &Value::Number(7.75));
    assert_eq!(r.names().len(), 1);
    assert_eq!(r.names()[0].refers_to, "Sheet1!$C$2:$C$3");
    let h = r.style_at(0, at("B1"));
    assert!(h.bold);
    assert_eq!(h.fill, Some(0x2F5F5F));
    assert_eq!(h.color, Some(0xFFFFFF));
    assert_eq!(h.h_align, HAlign::Center);
    assert_eq!(h.borders.bottom.style, BorderStyle::Medium);
    assert_eq!(h.borders.bottom.color, Some(0x112233));
    assert_eq!(r.style_at(0, at("C2")).num_fmt, "$#,##0.00");
    let w = r.style_at(0, at("A7"));
    assert!(w.wrap && w.italic && w.underline && w.strike);
    assert_eq!(w.v_align, VAlign::Top);
    assert_eq!(w.size, Some(14.0));
    assert_eq!(w.font.as_deref(), Some("Arial"));
    let s = r.sheet(0);
    assert_eq!(s.cols.size(0), 150.0);
    assert_eq!(s.rows.size(6), 40.0);
    assert!(s.rows.is_hidden(9));
    assert!(s.cols.is_hidden(5));
    assert_eq!(s.merges, vec![rng("A9:B9")]);
    assert_eq!(s.freeze, Some(at("A2")));
    assert_eq!(s.filter.as_ref().map(|f| f.range), Some(rng("A1:D3")));
    assert!(!s.show_gridlines);
    assert_eq!(s.tab_color, Some(0xFF8800));
    // Saving what was read gives the same again.
    let path2 = d.join("again.xlsx");
    save(&r, &path2, FileFormat::Xlsx, 0).unwrap();
    let r2 = open(&path2).unwrap();
    assert_eq!(r2.view(0, at("D4")).text, "$11.25");
    assert_eq!(r2.sheet(0).merges, vec![rng("A9:B9")]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn xlsx_keeps_the_1904_date_system() {
    let d = dir("x1904");
    let path = d.join("mac.xlsx");
    let mut b = Book::new();
    b.set_input(0, at("A1"), "1").unwrap();
    b.set_date1904(true);
    b.set_input(0, at("A2"), "1/2/1904").unwrap();
    assert_eq!(b.value(0, at("A2")), &Value::Number(1.0));
    save(&b, &path, FileFormat::Xlsx, 0).unwrap();
    let r = open(&path).unwrap();
    assert!(r.date1904());
    assert_eq!(r.view(0, at("A2")).text, "1/2/1904");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn csv_and_tsv_round_trip() {
    let d = dir("csv");
    let b = sample();
    let csv = d.join("out.csv");
    save(&b, &csv, FileFormat::Csv, 0).unwrap();
    let bytes = std::fs::read(&csv).unwrap();
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let text = String::from_utf8_lossy(&bytes[3..]).to_string();
    assert!(text.starts_with("Item,Qty,Price,Total\r\nTea,2,$3.50,$7.00\r\n\"Cake \"\"slice\"\"\",1,$4.25,$4.25\r\n"), "{text}");
    let r = open(&csv).unwrap();
    assert_eq!(r.sheet(0).name, "out");
    assert_eq!(r.value(0, at("A3")), &Value::Text("Cake \"slice\"".into()));
    assert_eq!(r.value(0, at("D2")), &Value::Number(7.0));
    assert_eq!(r.value(0, at("A6")), &Value::Number(45356.0));
    assert_eq!(r.value(0, at("A7")), &Value::Text("line one\nline two".into()));
    let tsv = d.join("out.tsv");
    save(&b, &tsv, FileFormat::Tsv, 1).unwrap();
    assert_eq!(std::fs::read_to_string(&tsv).unwrap(), "22.5\r\n7.75\r\n");
    // A semicolon file from a comma-decimal locale.
    let semi = d.join("semi.csv");
    std::fs::write(&semi, "a;b\r\n1;x\r\n").unwrap();
    let r = open(&semi).unwrap();
    assert_eq!(r.value(0, at("B2")), &Value::Text("x".into()));
    assert_eq!(r.value(0, at("A2")), &Value::Number(1.0));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn ods_round_trip() {
    let d = dir("ods");
    let path = d.join("book.ods");
    let b = sample();
    save(&b, &path, FileFormat::Ods, 0).unwrap();
    // The mimetype comes first, uncompressed.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(&bytes[38..84], b"application/vnd.oasis.opendocument.spreadsheet");
    let r = open(&path).unwrap();
    assert_eq!(r.sheets().len(), 2);
    assert_eq!(r.sheet(1).name, "Other Sheet");
    assert_eq!(r.value(0, at("A3")), &Value::Text("Cake \"slice\"".into()));
    assert_eq!(r.input_text(0, at("D4")), "=SUM(D2:D3)");
    assert_eq!(r.value(0, at("D4")), &Value::Number(11.25));
    assert_eq!(r.input_text(1, at("A1")), "=Sheet1!D4*2");
    assert_eq!(r.value(1, at("A1")), &Value::Number(22.5));
    assert_eq!(r.value(0, at("C6")), &Value::Bool(true));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn formats_and_errors() {
    assert_eq!(FileFormat::from_path(std::path::Path::new("x.XLSX")), Some(FileFormat::Xlsx));
    assert_eq!(FileFormat::from_path(std::path::Path::new("x.txt")), None);
    assert!(!FileFormat::Xls.can_write());
    assert_eq!(FileFormat::Ods.extension(), "ods");
    let d = dir("bad");
    let bad = d.join("bad.xlsx");
    std::fs::write(&bad, b"not a zip").unwrap();
    assert!(open(&bad).is_err());
    assert!(save(&Book::new(), &d.join("x.xls"), FileFormat::Xls, 0).is_err());
    assert!(open(&d.join("missing.csv")).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn printing() {
    let b = sample();
    let setup = PrintSetup::default();
    let pages = aos_core::paginate(&b, 0, &setup);
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].rows, (0, 6));
    assert_eq!(pages[0].cols, (0, 3));
    let pdf = aos_core::export_pdf(&b, 0, &PrintSetup { gridlines: true, headings: true, ..setup.clone() });
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(pdf.windows(9).any(|w| w == b"Helvetica"));
    // A long sheet breaks into pages down, then across.
    let mut big = Book::new();
    for r in 0..120u32 {
        for c in 0..12u32 {
            big.set_input(0, CellRef::new(r, c), &(r * c).to_string()).unwrap();
        }
    }
    let pages = aos_core::paginate(&big, 0, &setup);
    assert!(pages.len() >= 6, "{}", pages.len());
    assert_eq!(pages[0].rows.0, 0);
    assert_eq!(pages[1].cols, pages[0].cols);
    let fit = aos_core::paginate(&big, 0, &PrintSetup { fit: Some((1, 0)), ..setup.clone() });
    assert!(fit.iter().all(|p| p.cols == (0, 11)));
    assert!(fit[0].scale < 1.0);
    let area = aos_core::paginate(&big, 0, &PrintSetup { area: Some(rng("B2:C3")), ..setup.clone() });
    assert_eq!(area.len(), 1);
    assert_eq!((area[0].rows, area[0].cols), ((1, 2), (1, 2)));
    let (w, h) = aos_core::page_size_pt(&PrintSetup { paper: aos_core::Paper::A4, landscape: true, ..setup });
    assert!(w > h);
    // An empty book still prints one valid page.
    let empty = aos_core::export_pdf(&Book::new(), 0, &PrintSetup::default());
    assert!(empty.starts_with(b"%PDF-"));
    assert!(aos_core::paginate(&Book::new(), 0, &PrintSetup::default()).is_empty());
}

/// A workbook made here is set in the font it was given, and says so in the
/// file as its font 0, so another computer opening it is told a real font
/// rather than assuming Excel's. A cell that names Calibri keeps Calibri.
#[test]
fn a_new_books_default_font_is_written_as_its_default() {
    let d = dir("default-font");
    let path = d.join("book.xlsx");
    let mut b = Book::new();
    b.set_default_font("Noto Sans");
    b.set_input(0, at("A1"), "plain").unwrap();
    b.set_input(0, at("A2"), "named").unwrap();
    b.apply_style(0, &[rng("A1")], &|s| s.bold = true);
    b.apply_style(0, &[rng("A2")], &|s| s.font = Some("Calibri".into()));
    save(&b, &path, FileFormat::Xlsx, 0).unwrap();
    let r = open(&path).unwrap();
    assert_eq!(r.default_font(), "Noto Sans");
    assert_eq!(r.style_at(0, at("A1")).font, None, "follows the workbook");
    assert!(r.style_at(0, at("A1")).bold);
    assert_eq!(r.style_at(0, at("A2")).font.as_deref(), Some("Calibri"));
}

/// A workbook from Excel keeps Calibri as its default through a save, and
/// a cell in another font keeps that font.
#[test]
fn an_excel_workbooks_calibri_default_round_trips() {
    let d = dir("calibri-default");
    let path = d.join("book.xlsx");
    let mut b = Book::new();
    b.set_default_font("Calibri");
    b.set_input(0, at("A1"), "plain").unwrap();
    b.set_input(0, at("A2"), "named").unwrap();
    b.apply_style(0, &[rng("A2")], &|s| s.font = Some("Arial".into()));
    save(&b, &path, FileFormat::Xlsx, 0).unwrap();
    let r = open(&path).unwrap();
    assert_eq!(r.default_font(), "Calibri");
    assert_eq!(r.style_at(0, at("A1")).font, None);
    assert_eq!(r.style_at(0, at("A2")).font.as_deref(), Some("Arial"));
}
