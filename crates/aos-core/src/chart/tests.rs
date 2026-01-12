//! Charts: made from ranges, axis scaling, drawing, and .xlsx round trips
//! on hand-built files.

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use super::scale::{major_unit, nice};
use super::*;
use crate::io::{FileFormat, open, save};

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).unwrap()
}

fn rng(a1: &str) -> Range {
    Range::parse(a1).unwrap()
}

/// A book with a blank corner, two series down the columns and three
/// categories, on a sheet called Data.
fn sales() -> Book {
    let mut b = Book::new();
    b.rename_sheet(0, "Data").unwrap();
    let rows = [["", "North", "South"], ["Jan", "10", "20"], ["Feb", "30", "25"], ["Mar", "50", "15"]];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    b
}

#[test]
fn a_selection_with_headings_makes_series_down_the_columns() {
    let b = sales();
    let c = from_range(&b, 0, rng("A1:C4"), Kind::Column, None).unwrap();
    assert_eq!(c.series.len(), 2);
    assert_eq!(c.series[0].values, "Data!$B$2:$B$4");
    assert_eq!(c.series[0].categories.as_deref(), Some("Data!$A$2:$A$4"));
    assert_eq!(c.series[0].name, Some(Text::Ref("Data!$B$1".into())));
    assert_eq!(c.series[1].values, "Data!$C$2:$C$4");
    let plot = resolve(&b, 0, &c);
    assert_eq!(plot.categories, ["Jan", "Feb", "Mar"]);
    assert_eq!(plot.series[1].name, "South");
    assert_eq!(plot.series[0].values, [Some(10.0), Some(30.0), Some(50.0)]);
}

#[test]
fn a_wide_block_runs_its_series_along_the_rows_and_switches_back() {
    let mut b = Book::new();
    let rows = [["", "Q1", "Q2", "Q3", "Q4"], ["Tea", "1", "2", "3", "4"], ["Cake", "5", "6", "7", "8"]];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    let mut c = from_range(&b, 0, rng("A1:E3"), Kind::Line, None).unwrap();
    assert_eq!(c.series.len(), 2);
    assert_eq!(c.series[0].values, "Sheet1!$B$2:$E$2");
    assert_eq!(c.series[0].categories.as_deref(), Some("Sheet1!$B$1:$E$1"));
    assert_eq!(c.source(&b, 0), Some((0, rng("A1:E3"), true)));
    assert!(c.switch_row_col(&b, 0));
    assert_eq!(c.series.len(), 4);
    assert_eq!(c.series[0].values, "Sheet1!$B$2:$B$3");
    assert_eq!(c.series[0].name, Some(Text::Ref("Sheet1!$B$1".into())));
}

#[test]
fn numbers_without_headings_number_the_series_and_categories() {
    let mut b = Book::new();
    for (i, v) in ["4", "8", "15"].iter().enumerate() {
        b.set_input(0, CellRef::new(i as u32, 0), v).unwrap();
    }
    let c = from_range(&b, 0, rng("A1:A3"), Kind::Column, None).unwrap();
    let plot = resolve(&b, 0, &c);
    assert_eq!(plot.series[0].name, "Series1");
    assert_eq!(plot.categories, ["1", "2", "3"]);
}

#[test]
fn a_scatter_chart_takes_the_first_column_as_x() {
    let mut b = Book::new();
    let rows = [["X", "Y"], ["1", "2"], ["2", "4"], ["3", "9"]];
    let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
    b.set_inputs(0, at("A1"), &rows).unwrap();
    let c = from_range(&b, 0, rng("A1:B4"), Kind::Scatter, None).unwrap();
    assert_eq!(c.series.len(), 1);
    assert_eq!(c.series[0].categories.as_deref(), Some("Sheet1!$A$2:$A$4"));
    assert_eq!(c.series[0].values, "Sheet1!$B$2:$B$4");
    let plot = resolve(&b, 0, &c);
    assert_eq!(plot.series[0].xs, [Some(1.0), Some(2.0), Some(3.0)]);
    assert_eq!(recommend(&b, 0, rng("A1:B4"))[0].kind, Kind::Scatter);
}

#[test]
fn recommended_charts_offer_a_pie_for_one_short_series() {
    let mut b = sales();
    b.set_input(0, at("C1"), "").unwrap();
    let kinds: Vec<Kind> = recommend(&b, 0, rng("A1:B4")).iter().map(|s| s.kind).collect();
    assert_eq!(kinds[0], Kind::Column);
    assert!(kinds.contains(&Kind::Pie));
    assert!(!recommend(&sales(), 0, rng("A1:C4")).iter().any(|s| s.kind == Kind::Pie));
}

#[test]
fn hidden_rows_and_empty_cells_follow_the_settings() {
    let mut b = sales();
    b.set_hidden(0, true, 2, 2, true);
    b.set_input(0, at("B4"), "").unwrap();
    let mut c = from_range(&b, 0, rng("A1:C4"), Kind::Line, None).unwrap();
    assert_eq!(resolve(&b, 0, &c).series[0].values, [Some(10.0), None]);
    c.show_hidden = true;
    c.empty = Empty::Zero;
    assert_eq!(resolve(&b, 0, &c).series[0].values, [Some(10.0), Some(30.0), Some(0.0)]);
}

#[test]
fn axes_are_scaled_to_nice_numbers() {
    let s = nice(0.0, 100.0, None, None);
    assert_eq!((s.min, s.max, s.major), (0.0, 120.0, 20.0));
    let s = nice(10.0, 50.0, None, None);
    assert_eq!((s.min, s.max, s.major), (0.0, 60.0, 10.0));
    // Bunched far from zero: zero is left out.
    let s = nice(950.0, 1000.0, None, None);
    assert!(s.min > 0.0 && s.min <= 950.0 && s.max >= 1000.0);
    let s = nice(-30.0, -10.0, None, None);
    assert_eq!(s.max, 0.0);
    assert!(s.min <= -30.0);
    let s = nice(0.0, 7.0, None, None);
    assert_eq!((s.max, s.major), (8.0, 1.0));
    assert_eq!(nice(0.0, 100.0, Some(0.0), Some(50.0)).max, 50.0);
    assert_eq!(major_unit(105.0), 20.0);
    assert_eq!(major_unit(0.9), 0.1);
    assert_eq!(nice(0.0, 0.3, None, None).ticks().last().copied(), Some(0.35));
}

#[test]
fn a_clustered_column_draws_a_bar_per_point() {
    let b = sales();
    let c = from_range(&b, 0, rng("A1:C4"), Kind::Column, None).unwrap();
    let plot = resolve(&b, 0, &c);
    let shapes = render(&c, &plot, 480.0, 288.0, 1.0, false);
    let bars = shapes.iter().filter(|p| matches!(p, Prim::Rect { fill: Some(f), .. } if *f == 0x4472C4 || *f == 0xED7D31)).count();
    // Six columns and two legend keys.
    assert_eq!(bars, 8);
    assert!(shapes.iter().any(|p| matches!(p, Prim::Text { text, .. } if text == "Chart Title")));
    let mut pie = c.clone();
    pie.set_type(Kind::Pie, Grouping::Clustered, false);
    let plot = resolve(&b, 0, &pie);
    assert_eq!(render(&pie, &plot, 300.0, 300.0, 1.0, false).iter().filter(|p| matches!(p, Prim::Poly { .. })).count(), 3);
}

#[test]
fn the_print_path_gets_each_chart_at_its_place() {
    let mut b = sales();
    let mut c = from_range(&b, 0, rng("A1:C4"), Kind::Line, None).unwrap();
    c.anchor = Anchor::place(b.sheet(0), at("B2"));
    b.edit_meta(0, |m| m.drawings.charts.push(c));
    let p = placed(&b, 0);
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].x, p[0].y, p[0].w, p[0].h), (64.0, 20.0, 480.0, 288.0));
    assert!(p[0].prims.iter().any(|s| matches!(s, Prim::Line { pts, .. } if pts.len() == 3)));
}

#[test]
fn anchors_and_references_follow_inserted_rows_and_renamed_sheets() {
    let mut b = sales();
    let mut c = from_range(&b, 0, rng("A1:C4"), Kind::Column, None).unwrap();
    c.anchor = Anchor::place(b.sheet(0), at("E2"));
    b.edit_meta(0, |m| m.drawings.charts.push(c));
    b.insert_rows(0, 0, 2);
    let c = &b.sheet(0).drawings.charts[0];
    assert_eq!(c.anchor.from, at("E4"));
    assert_eq!(c.series[0].values, "Data!$B$4:$B$6");
    assert_eq!(c.series[0].name, Some(Text::Ref("Data!$B$3".into())));
    b.rename_sheet(0, "Sales 2026").unwrap();
    assert_eq!(b.sheet(0).drawings.charts[0].series[0].values, "'Sales 2026'!$B$4:$B$6");
    assert_eq!(resolve(&b, 0, &b.sheet(0).drawings.charts[0]).series[0].values[2], Some(50.0));
    assert!(b.undo());
    assert!(b.undo());
    assert_eq!(b.sheet(0).drawings.charts[0].anchor.from, at("E2"));
}

#[test]
fn an_anchor_snaps_to_cell_edges() {
    let b = Book::new();
    let a = Anchor::from_rect(b.sheet(0), 70.0, 25.0, 100.0, 50.0, true);
    assert_eq!((a.from, a.from_dx, a.from_dy), (at("B2"), 0.0, 0.0));
    let a = Anchor::from_rect(b.sheet(0), 70.0, 25.0, 100.0, 50.0, false);
    assert_eq!((a.from, a.from_dx, a.from_dy), (at("B2"), 6.0, 5.0));
    let (x, y, w, h) = a.rect(b.sheet(0));
    assert_eq!((x, y, w, h), (70.0, 25.0, 100.0, 50.0));
}

// ---------------------------------------------------------------- .xlsx

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aos-chart-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        out.start_file(name.as_str(), opts).unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..src.len())
        .map(|i| {
            let mut f = src.by_index(i).unwrap();
            let name = f.name().unwrap().to_string();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            (name, data)
        })
        .collect()
}

const CHART_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><c:roundedCorners val="0"/><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>Sales</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Data!$B$1</c:f></c:strRef></c:tx><c:spPr><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="123456"/></a:gs><a:gs pos="100000"><a:srgbClr val="654321"/></a:gs></a:gsLst></a:gradFill></c:spPr><c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser><c:ser><c:idx val="1"/><c:order val="1"/><c:tx><c:strRef><c:f>Data!$C$1</c:f></c:strRef></c:tx><c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:val></c:ser><c:gapWidth val="219"/><c:axId val="111"/><c:axId val="222"/></c:barChart><c:catAx><c:axId val="111"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="222"/></c:catAx><c:valAx><c:axId val="222"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:numFmt formatCode="General" sourceLinked="1"/><c:crossAx val="111"/></c:valAx></c:plotArea><c:legend><c:legendPos val="r"/><c:overlay val="0"/></c:legend><c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/><c:extLst><c:ext uri="{56B9EC1D-385E-4148-901F-78D8002777C0}"><c16r3:dataDisplayOptions16 xmlns:c16r3="http://schemas.microsoft.com/office/drawing/2017/03/chart"><c16r3:dispNaAsBlank val="1"/></c16r3:dataDisplayOptions16></c:ext></c:extLst></c:chart><c:externalData r:id="rId9"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#;

/// An .xlsx as Excel lays one out, written by hand: one sheet of data and
/// a clustered column chart over it, its chart part carrying a gradient,
/// an extension and an embedded-workbook link this model does not read.
fn fixture() -> Vec<u8> {
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let cell = |r: &str, v: &str| {
        if v.parse::<f64>().is_ok() {
            format!(r#"<c r="{r}"><v>{v}</v></c>"#)
        } else {
            format!(r#"<c r="{r}" t="inlineStr"><is><t>{v}</t></is></c>"#)
        }
    };
    let rows = [["", "North", "South"], ["Jan", "10", "20"], ["Feb", "30", "25"], ["Mar", "50", "15"]];
    let mut data = String::new();
    for (i, row) in rows.iter().enumerate() {
        data.push_str(&format!(r#"<row r="{}">"#, i + 1));
        for (j, v) in row.iter().enumerate() {
            if !v.is_empty() {
                data.push_str(&cell(&format!("{}{}", crate::addr::col_name(j as u32), i + 1), v));
            }
        }
        data.push_str("</row>");
    }
    let files = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/><Override PartName="/xl/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#.to_string()),
        ("_rels/.rels", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{rel}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{rel}"><sheetData>{data}</sheetData><drawing r:id="rId1"/></worksheet>"#)),
        ("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#)),
        ("xl/drawings/drawing1.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>95250</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>11</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>16</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Sales Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="{rel}" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#)),
        ("xl/drawings/_rels/drawing1.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/chart" Target="../charts/chart1.xml"/></Relationships>"#)),
        ("xl/charts/chart1.xml", CHART_XML.to_string()),
    ];
    zip(&files.map(|(n, d)| (n.to_string(), d.into_bytes())))
}

/// Save as .xlsx, with the chart parts as read put back as
/// `io::parts::finish` puts them back once WP3's patch is wired there.
fn save_patched(book: &Book, path: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    save(book, path, FileFormat::Xlsx, 0).unwrap();
    let mut files = unzip(&std::fs::read(path).unwrap());
    if xlsx::wants_patch(book) {
        xlsx::patch_xlsx(book, &mut files).unwrap();
        std::fs::write(path, zip(&files)).unwrap();
    }
    files
}

fn part(files: &[(String, Vec<u8>)], prefix: &str) -> String {
    let (_, data) = files.iter().find(|(n, _)| n.starts_with(prefix) && n.ends_with(".xml")).unwrap();
    String::from_utf8_lossy(data).into_owned()
}

#[test]
fn a_chart_is_read_from_its_drawing_and_chart_parts() {
    let d = dir("read");
    let path = d.join("in.xlsx");
    std::fs::write(&path, fixture()).unwrap();
    let book = open(&path).unwrap();
    let charts = &book.sheet(0).drawings.charts;
    assert_eq!(charts.len(), 1);
    let c = &charts[0];
    assert_eq!(c.name, "Sales Chart");
    assert_eq!((c.kind, c.grouping), (Kind::Column, Grouping::Clustered));
    assert_eq!(c.anchor.from, at("E2"));
    assert_eq!(c.anchor.from_dx, 10.0);
    assert_eq!(c.anchor.to, at("L17"));
    assert_eq!(c.title.as_deref(), Some("Sales"));
    assert_eq!(c.legend, Some(LegendPos::Right));
    assert!(c.val_axis.gridlines && !c.cat_axis.gridlines);
    assert_eq!(c.series.len(), 2);
    assert_eq!(c.series[1].values, "Data!$C$2:$C$4");
    assert_eq!(c.series[0].name, Some(Text::Ref("Data!$B$1".into())));
    assert_eq!(resolve(&book, 0, c).series[1].values, [Some(20.0), Some(25.0), Some(15.0)]);
}

#[test]
fn an_unchanged_chart_goes_back_as_it_was_read() {
    let d = dir("keep");
    let path = d.join("in.xlsx");
    std::fs::write(&path, fixture()).unwrap();
    let book = open(&path).unwrap();
    let out = d.join("out.xlsx");
    let files = save_patched(&book, &out);
    let chart = part(&files, "xl/charts/chart");
    assert!(chart.contains("gradFill") && chart.contains("dataDisplayOptions16"));
    assert!(!chart.contains("externalData"), "the link to an embedded workbook that was not kept is dropped");
    let again = open(&out).unwrap();
    let (a, b) = (&book.sheet(0).drawings.charts[0], &again.sheet(0).drawings.charts[0]);
    assert!(a.part_eq(b));
    assert_eq!((a.anchor.from, a.anchor.to), (b.anchor.from, b.anchor.to));
    assert_eq!(b.name, "Sales Chart");
}

#[test]
fn a_changed_chart_is_written_from_the_model() {
    let d = dir("changed");
    let path = d.join("in.xlsx");
    std::fs::write(&path, fixture()).unwrap();
    let mut book = open(&path).unwrap();
    book.edit_meta(0, |m| {
        let c = &mut m.drawings.charts[0];
        c.set_type(Kind::Line, Grouping::Clustered, false);
        c.legend = Some(LegendPos::Top);
        c.series[1].trendline = true;
        c.val_axis.num_fmt = Some("0.0".into());
    });
    let out = d.join("out.xlsx");
    let files = save_patched(&book, &out);
    assert!(!part(&files, "xl/charts/chart").contains("dataDisplayOptions16"));
    let back = open(&out).unwrap();
    let c = &back.sheet(0).drawings.charts[0];
    assert_eq!(c.kind, Kind::Line);
    assert!(c.markers);
    assert_eq!(c.legend, Some(LegendPos::Top));
    assert!(c.series[1].trendline && !c.series[0].trendline);
    assert_eq!(c.val_axis.num_fmt.as_deref(), Some("0.0"));
    assert_eq!(c.series[0].values, "Data!$B$2:$B$4");
    assert_eq!(c.title.as_deref(), Some("Sales"));
}

#[test]
fn every_chart_type_round_trips_through_xlsx() {
    let d = dir("types");
    for t in ALL_TYPES {
        let mut book = sales();
        let mut c = from_range(&book, 0, rng("A1:C4"), t.kind, None).unwrap();
        c.set_type(t.kind, t.grouping, t.combo);
        c.anchor = Anchor::place(book.sheet(0), at("E2"));
        c.name = "Chart 1".into();
        c.data_labels = true;
        c.palette = 2;
        c.legend = None;
        let made = c.clone();
        book.edit_meta(0, |m| m.drawings.charts.push(c));
        let out = d.join("out.xlsx");
        save_patched(&book, &out);
        let back = open(&out).unwrap();
        let r = &back.sheet(0).drawings.charts[0];
        assert_eq!((r.kind, r.grouping, r.is_combo()), (made.kind, made.grouping, t.combo), "{}", t.label);
        assert_eq!(r.series.len(), made.series.len(), "{}", t.label);
        assert_eq!(r.series.last().unwrap().secondary, t.combo, "{}", t.label);
        assert_eq!(r.markers, made.markers, "{}", t.label);
        assert!(r.data_labels && r.legend.is_none(), "{}", t.label);
        assert_eq!(r.anchor.from, at("E2"), "{}", t.label);
        if !t.kind.is_round() {
            assert_eq!(r.series[0].color, Some(palette_color(2, 0)), "{}", t.label);
        }
    }
}
