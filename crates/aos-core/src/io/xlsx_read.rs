//! Reading .xlsx directly from its OOXML parts (zip + quick-xml).
//!
//! calamine reads values and formulas but not styles, column widths, merges
//! or panes, which a spreadsheet application has to keep. umya-spreadsheet
//! reads everything but builds a heavyweight object model of its own and pulls
//! in a long tail of dependencies. The parts that matter are small and well
//! specified, so they are read here: the workbook, its relationships, shared
//! strings, styles (with the theme for theme colours) and each worksheet,
//! streamed rather than built into a tree so a million-row sheet is not held
//! twice.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use zip::ZipArchive;

use super::keep::{self, Visibility};
use super::xml::{Attrs, Ev, Node, tree, walk};
use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, DefinedName};
use crate::formula::rewrite::adjust_for_copy;
use crate::numfmt;
use crate::rich::{RichText, Run, RunFont, Script};
use crate::sheet::{AutoFilter, Cell, Sheet};
use crate::style::{Border, BorderStyle, Borders, HAlign, Rgb, Style, StyleId, StyleTable, VAlign};
use crate::value::{CellError, Value};

struct Parts {
    zip: ZipArchive<BufReader<File>>,
    /// Lower-cased part name to the name in the archive.
    names: HashMap<String, String>,
}

impl Parts {
    fn read(&mut self, name: &str) -> Option<String> {
        String::from_utf8(self.read_bytes(name)?).ok()
    }

    /// A part as it is stored, for the binary parts kept to be written back.
    fn read_bytes(&mut self, name: &str) -> Option<Vec<u8>> {
        let real = self.names.get(&name.trim_start_matches('/').to_lowercase())?.clone();
        let mut f = self.zip.by_name(&real).ok()?;
        let mut b = Vec::new();
        f.read_to_end(&mut b).ok()?;
        Some(b)
    }
}

pub(crate) fn read(path: &Path) -> Result<Book, String> {
    let file = File::open(path).map_err(|e| format!("Could not open the file: {e}"))?;
    let zip = ZipArchive::new(BufReader::new(file)).map_err(|e| format!("This is not a valid .xlsx file: {e}"))?;
    let names: HashMap<String, String> = zip.file_names().filter_map(Result::ok).map(|n| (n.to_lowercase(), n.to_string())).collect();
    let all_names: Vec<String> = names.values().cloned().collect();
    let mut parts = Parts { zip, names };

    let wb = tree(&parts.read("xl/workbook.xml").ok_or("The workbook part is missing from this .xlsx file.")?)?;
    let rels = parts.read("xl/_rels/workbook.xml.rels").map(|x| tree(&x)).transpose()?.unwrap_or_default();
    let targets: HashMap<String, String> = rels
        .all("Relationship")
        .filter_map(|r| {
            let t = r.attr("Target")?;
            let path = if let Some(abs) = t.strip_prefix('/') { abs.to_string() } else { format!("xl/{t}") };
            Some((r.attr("Id")?.to_string(), path))
        })
        .collect();
    let theme = parts
        .read("xl/theme/theme1.xml")
        .and_then(|x| tree(&x).ok())
        .map(|t| theme_colors(&t))
        .filter(|c| c.len() >= 10)
        .unwrap_or_else(|| OFFICE_THEME.to_vec());

    let mut book = Book::empty();
    // An .xlsx names its own default font as font 0 of its styles, which
    // `read_styles` reads. One with no styles at all is Excel's own default.
    book.default_font = "Calibri".to_string();
    book.date1904 = wb.child("workbookPr").and_then(|p| p.attrs.flag("date1904")).unwrap_or(false);
    let xfs = match parts.read("xl/styles.xml") {
        Some(x) => read_styles(&tree(&x)?, &theme, &mut book),
        None => Vec::new(),
    };
    let shared = match parts.read("xl/sharedStrings.xml") {
        Some(x) => shared_strings(&x, &theme, &mut book)?,
        None => Vec::new(),
    };

    let sheets = wb.child("sheets").map(|s| s.all("sheet").cloned().collect::<Vec<Node>>()).unwrap_or_default();
    for sh in &sheets {
        let name = sh.attr("name").unwrap_or("Sheet").to_string();
        let target = sh.attr("id").and_then(|id| targets.get(id)).cloned();
        let mut sheet = Sheet::new(&name);
        sheet.kept.visibility = match sh.attr("state") {
            Some("hidden") => Visibility::Hidden,
            Some("veryHidden") => Visibility::VeryHidden,
            _ => Visibility::Visible,
        };
        if let Some(path) = target
            && let Some(xml) = parts.read(&path)
        {
            read_sheet(&xml, &mut sheet, &Context { shared: &shared, styles: &book.styles, xfs: &xfs, theme: &theme, default_font: &book.default_font })?;
            let mut read = |name: &str| parts.read(name);
            super::parts::read_sheet(&mut super::parts::SheetSource::new(&xml, &path, &mut read), &mut sheet)?;
        }
        book.sheets.push(sheet);
    }
    if book.sheets.is_empty() {
        return Err("This .xlsx file has no worksheets.".into());
    }
    if let Some(dn) = wb.child("definedNames") {
        for n in dn.all("definedName") {
            let Some(name) = n.attr("name") else { continue };
            if name.starts_with("_xlnm.") || name.starts_with("_xl") {
                continue;
            }
            let scope = n.attrs.num::<usize>("localSheetId").filter(|&i| i < book.sheets.len());
            book.names.push(DefinedName { name: name.to_string(), scope, refers_to: n.text.trim().trim_start_matches('=').to_string() });
        }
    }
    let mut read = |name: &str| parts.read(name);
    super::parts::read_book(&mut super::parts::BookSource::new(&all_names, &mut read), &mut book)?;
    super::keep::load(&mut book, &mut |name: &str| parts.read_bytes(name));
    book.recalc_all();
    book.clear_history();
    Ok(book)
}

/// A string read from the shared strings or an inline string: its text, and
/// its runs when they have fonts of their own.
type Text = (String, Option<Box<RichText>>);

fn shared_strings(xml: &str, theme: &[Rgb], book: &mut Book) -> Result<Vec<Text>, String> {
    let mut out = Vec::new();
    let mut runs = Runs::default();
    walk(xml, |ev| {
        match ev {
            Ev::Start("si", _) => runs = Runs::default(),
            Ev::End("si") => out.push(runs.finish()),
            Ev::Empty("si", _) => out.push((String::new(), None)),
            ev => runs.feed(&ev, theme, &book.default_font),
        }
        Ok(())
    })?;
    if runs.phonetic {
        keep::lose(&mut book.kept.lost, "Phonetic guides (furigana)");
    }
    Ok(out)
}

/// Reads the inside of an `<si>` or `<is>`: plain `<t>` text, or `<r>` runs
/// each with an optional `<rPr>` font. Phonetic runs (`<rPh>`) are passed
/// over.
#[derive(Default)]
struct Runs {
    plain: String,
    runs: Vec<Run>,
    run: Option<Run>,
    in_rpr: bool,
    in_t: bool,
    in_phonetic: bool,
    /// Whether any string had phonetic runs.
    phonetic: bool,
}

impl Runs {
    fn feed(&mut self, ev: &Ev, theme: &[Rgb], default_font: &str) {
        match ev {
            Ev::Start("rPh", _) => {
                self.in_phonetic = true;
                self.phonetic = true;
            }
            Ev::End("rPh") => self.in_phonetic = false,
            Ev::Start("r", _) if !self.in_phonetic => self.run = Some(Run::default()),
            Ev::End("r") if !self.in_phonetic => self.runs.extend(self.run.take()),
            Ev::Start("rPr", _) | Ev::Empty("rPr", _) => {
                self.in_rpr = matches!(ev, Ev::Start(..));
                if let Some(r) = &mut self.run {
                    r.font = Some(RunFont::default());
                }
            }
            Ev::End("rPr") => self.in_rpr = false,
            Ev::Start(name, a) | Ev::Empty(name, a) if self.in_rpr => {
                let Some(f) = self.run.as_mut().and_then(|r| r.font.as_mut()) else { return };
                let on = a.get("val").is_none_or(|v| v != "0" && v != "false" && v != "none");
                match *name {
                    "b" => f.bold = on,
                    "i" => f.italic = on,
                    "u" => f.underline = on,
                    "strike" => f.strike = on,
                    "sz" => f.size = a.num::<f32>("val").filter(|&z| z != 11.0),
                    "color" => f.color = color_of(a, theme, true),
                    "rFont" => f.name = a.get("val").filter(|n| *n != default_font).map(str::to_string),
                    "vertAlign" => {
                        f.script = match a.get("val") {
                            Some("superscript") => Script::Superscript,
                            Some("subscript") => Script::Subscript,
                            _ => Script::Baseline,
                        }
                    }
                    _ => {}
                }
            }
            Ev::Start("t", _) if !self.in_phonetic => self.in_t = true,
            Ev::End("t") => self.in_t = false,
            Ev::Text(t) if self.in_t && !self.in_phonetic => match &mut self.run {
                Some(r) => r.text.push_str(t),
                None => self.plain.push_str(t),
            },
            _ => {}
        }
    }

    /// The text read, and the runs when any has a font of its own. Clears
    /// the string for the next one.
    fn finish(&mut self) -> Text {
        let plain = std::mem::take(&mut self.plain);
        let runs = std::mem::take(&mut self.runs);
        self.run = None;
        if runs.is_empty() {
            return (plain, None);
        }
        let text = plain + &runs.iter().map(|r| r.text.as_str()).collect::<String>();
        let rich = runs.iter().any(|r| r.font.is_some()).then(|| Box::new(RichText { runs }));
        (text, rich)
    }
}

/// The default Office theme's palette, for files that carry no theme part.
const OFFICE_THEME: [Rgb; 12] =
    [0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72];

/// The theme palette in the order styles index it: light 1, dark 1, light 2,
/// dark 2, accents 1 to 6, hyperlink, followed hyperlink.
fn theme_colors(theme: &Node) -> Vec<Rgb> {
    let Some(scheme) = theme.find("clrScheme") else { return Vec::new() };
    let mut colors: Vec<Rgb> = scheme
        .children
        .iter()
        .map(|c| {
            c.children
                .first()
                .and_then(|x| x.attr("val").filter(|_| x.name == "srgbClr").or_else(|| x.attr("lastClr")))
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .unwrap_or(0)
        })
        .collect();
    if colors.len() >= 4 {
        colors.swap(0, 1);
        colors.swap(2, 3);
    }
    colors
}

/// Lighten or darken a colour by a tint in -1..1, the way Office does: in
/// HSL space, scaling the luminance towards black or white.
fn apply_tint(rgb: Rgb, tint: f64) -> Rgb {
    if tint == 0.0 {
        return rgb;
    }
    let (r, g, b) = (((rgb >> 16) & 255) as f64 / 255.0, ((rgb >> 8) & 255) as f64 / 255.0, (rgb & 255) as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let mut l = (max + min) / 2.0;
    let d = max - min;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (to(r1) << 16) | (to(g1) << 8) | to(b1)
}

/// A colour element: rgb="FFRRGGBB", theme="n" (with tint) or indexed="n".
/// The automatic colours (no attribute, or indexed 64/65) give None.
fn color(node: Option<&Node>, theme: &[Rgb], is_font: bool) -> Option<Rgb> {
    color_of(&node?.attrs, theme, is_font)
}

/// A colour from a colour element's attributes; see [`color`].
fn color_of(n: &Attrs, theme: &[Rgb], is_font: bool) -> Option<Rgb> {
    let tint: f64 = n.num("tint").unwrap_or(0.0);
    if let Some(rgb) = n.get("rgb") {
        let v = u32::from_str_radix(rgb.trim_start_matches('#'), 16).ok()?;
        return Some(apply_tint(v & 0xFF_FFFF, tint));
    }
    if let Some(t) = n.num::<usize>("theme") {
        // Text 1 untinted is the default font colour, not a choice.
        if is_font && t == 1 && tint == 0.0 {
            return None;
        }
        return theme.get(t).map(|&c| apply_tint(c, tint));
    }
    if let Some(i) = n.num::<usize>("indexed") {
        if i >= 64 {
            return None;
        }
        return numfmt::indexed_color(i).map(|c| apply_tint(c, tint));
    }
    None
}

fn border_style(s: &str) -> BorderStyle {
    match s {
        "thin" => BorderStyle::Thin,
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => BorderStyle::Medium,
        "thick" => BorderStyle::Thick,
        "dashed" | "dashDot" | "dashDotDot" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "hair" => BorderStyle::Hair,
        _ => BorderStyle::None,
    }
}

/// Read styles.xml into the book's style table; returns the StyleId of each
/// cellXfs entry, which is what a cell's s="n" indexes.
fn read_styles(st: &Node, theme: &[Rgb], book: &mut Book) -> Vec<StyleId> {
    let mut fmts: HashMap<u32, String> = HashMap::new();
    if let Some(nf) = st.child("numFmts") {
        for f in nf.all("numFmt") {
            if let (Some(id), Some(code)) = (f.attrs.num::<u32>("numFmtId"), f.attr("formatCode")) {
                fmts.insert(id, code.to_string());
            }
        }
    }
    let fonts: Vec<&Node> = st.child("fonts").map(|f| f.all("font").collect()).unwrap_or_default();
    let fills: Vec<&Node> = st.child("fills").map(|f| f.all("fill").collect()).unwrap_or_default();
    let borders: Vec<&Node> = st.child("borders").map(|f| f.all("border").collect()).unwrap_or_default();
    // Font 0 is the workbook's default font, the one every cell without a
    // font of its own is in. A cell naming the same font names no font of its
    // own, so it follows the workbook; a cell naming any other font keeps it.
    if let Some(name) = fonts.first().and_then(|font| font.child("name")).and_then(|n| n.attr("val"))
        && !name.trim().is_empty()
    {
        book.default_font = name.to_string();
    }
    // Its size is the workbook's default size. A cell's own size is kept
    // whenever it is not 11, the size a style without one is drawn at, so
    // font 0's size is kept apart to be written back as the default.
    book.kept.default_size = fonts.first().and_then(|f| f.child("sz")).and_then(|z| z.attrs.num::<f32>("val")).filter(|&z| z != 11.0);
    let default_font = book.default_font.clone();
    let Some(xfs) = st.child("cellXfs") else { return Vec::new() };
    note_lost_styles(xfs, &fonts, &fills, &borders, &mut book.kept.lost);
    let on = |n: &Node, k: &str| n.child(k).is_some_and(|c| c.attr("val").is_none_or(|v| v != "0" && v != "false" && v != "none"));
    xfs.all("xf")
        .map(|xf| {
            let mut s = Style::default();
            let fmt_id: u32 = xf.attrs.num("numFmtId").unwrap_or(0);
            s.num_fmt = fmts.get(&fmt_id).cloned().or_else(|| numfmt::builtin(fmt_id).map(str::to_string)).unwrap_or_default();
            if s.num_fmt.eq_ignore_ascii_case("general") {
                s.num_fmt.clear();
            }
            if let Some(font) = xf.attrs.num::<usize>("fontId").and_then(|i| fonts.get(i)) {
                s.bold = on(font, "b");
                s.italic = on(font, "i");
                s.underline = on(font, "u");
                s.strike = on(font, "strike");
                s.size = font.child("sz").and_then(|z| z.attrs.num::<f32>("val")).filter(|&z| z != 11.0);
                s.font = font.child("name").and_then(|n| n.attr("val")).filter(|n| *n != default_font).map(str::to_string);
                s.color = color(font.child("color"), theme, true);
            }
            if let Some(fill) = xf.attrs.num::<usize>("fillId").and_then(|i| fills.get(i))
                && let Some(p) = fill.child("patternFill")
                && p.attr("patternType").is_some_and(|t| t != "none" && t != "gray125")
            {
                s.fill = color(p.child("fgColor"), theme, false).or_else(|| color(p.child("bgColor"), theme, false));
            }
            if let Some(b) = xf.attrs.num::<usize>("borderId").and_then(|i| borders.get(i)) {
                let side = |names: [&str; 2]| -> Border {
                    let n = names.iter().find_map(|k| b.child(k));
                    match n {
                        Some(n) => Border { style: border_style(n.attr("style").unwrap_or("")), color: color(n.child("color"), theme, false) },
                        None => Border::default(),
                    }
                };
                s.borders = Borders {
                    left: side(["left", "start"]),
                    right: side(["right", "end"]),
                    top: side(["top", "top"]),
                    bottom: side(["bottom", "bottom"]),
                };
                for side in [&mut s.borders.left, &mut s.borders.right, &mut s.borders.top, &mut s.borders.bottom] {
                    if side.style == BorderStyle::None {
                        *side = Border::default();
                    }
                }
            }
            if let Some(a) = xf.child("alignment") {
                s.h_align = match a.attr("horizontal").unwrap_or("") {
                    "left" => HAlign::Left,
                    "center" => HAlign::Center,
                    "right" => HAlign::Right,
                    "fill" => HAlign::Fill,
                    "justify" | "distributed" => HAlign::Justify,
                    "centerContinuous" => HAlign::CenterAcross,
                    _ => HAlign::General,
                };
                s.v_align = match a.attr("vertical").unwrap_or("") {
                    "top" => VAlign::Top,
                    "center" | "justify" | "distributed" => VAlign::Center,
                    _ => VAlign::Bottom,
                };
                s.wrap = a.attrs.flag("wrapText").unwrap_or(false);
                s.indent = a.attrs.num("indent").unwrap_or(0);
            }
            // Format Cells > Protection (WP9): locked unless it says not.
            if let Some(p) = xf.child("protection") {
                s.unlocked = p.attrs.flag("locked") == Some(false);
                s.hidden = p.attrs.flag("hidden") == Some(true);
            }
            book.styles.intern(s)
        })
        .collect()
}

/// What the styles in use say that a style here cannot: noted for the Info
/// page, since saving writes the nearest look instead.
fn note_lost_styles<'a>(xfs: &Node, fonts: &[&'a Node], fills: &[&'a Node], borders: &[&'a Node], lost: &mut Vec<String>) {
    let themed = |n: &Node, is_font: bool| {
        n.children.iter().any(|c| {
            matches!(c.name.as_str(), "color" | "fgColor" | "bgColor")
                && c.attr("theme").is_some_and(|t| !(is_font && t == "1" && c.attrs.num::<f64>("tint").unwrap_or(0.0) == 0.0))
        })
    };
    for xf in xfs.all("xf") {
        let pick = |list: &[&'a Node], key: &str| xf.attrs.num::<usize>(key).and_then(|i| list.get(i).copied());
        let mut theme = false;
        if let Some(font) = pick(fonts, "fontId") {
            theme |= themed(font, true);
            if font.child("u").and_then(|u| u.attr("val")).is_some_and(|v| v != "single" && v != "none") {
                keep::lose(lost, "Double and accounting underlines (saved as single)");
            }
            if font.child("vertAlign").and_then(|v| v.attr("val")).is_some_and(|v| v != "baseline") {
                keep::lose(lost, "Superscript and subscript in cell formats");
            }
        }
        if let Some(fill) = pick(fills, "fillId") {
            if fill.child("gradientFill").is_some() {
                keep::lose(lost, "Gradient fills");
            }
            if let Some(p) = fill.child("patternFill") {
                theme |= themed(p, false);
                if p.attr("patternType").is_some_and(|t| !matches!(t, "none" | "solid" | "gray125")) {
                    keep::lose(lost, "Pattern fills (saved as solid colours)");
                }
            }
        }
        if let Some(b) = pick(borders, "borderId") {
            for side in &b.children {
                theme |= themed(side, false);
                let style = side.attr("style").unwrap_or("none");
                if side.name == "diagonal" && style != "none" {
                    keep::lose(lost, "Diagonal borders");
                } else if matches!(style, "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" | "dashDot" | "dashDotDot") {
                    keep::lose(lost, "Dash-dot border styles (saved as the nearest style)");
                }
            }
        }
        if theme {
            keep::lose(lost, "Theme colours in cells (saved as fixed colours, which a new theme will not change)");
        }
        if let Some(a) = xf.child("alignment") {
            if a.attrs.num::<i32>("textRotation").is_some_and(|r| r != 0) {
                keep::lose(lost, "Rotated and vertical text");
            }
            if a.attrs.flag("shrinkToFit") == Some(true) {
                keep::lose(lost, "Shrink to fit");
            }
        }
    }
}

/// Excel column width as stored (characters of the default font's 7-pixel
/// digit, padding included) to pixels at 100%.
pub(crate) fn width_chars_to_px(w: f64) -> f32 {
    (w * 7.0 + 0.5).trunc() as f32
}

/// Points to pixels at 96 dpi.
pub(crate) fn pt_to_px(pt: f64) -> f32 {
    (pt * 4.0 / 3.0).round() as f32
}

#[derive(Default)]
struct CellState {
    at: CellRef,
    kind: String,
    style: StyleId,
    value: String,
    inline: Text,
    formula: String,
    f_kind: String,
    f_si: Option<u32>,
    has_f: bool,
}

#[derive(PartialEq)]
enum TextTarget {
    None,
    V,
    F,
}

/// What every worksheet is read against: the shared strings, the cell
/// formats, the theme palette and the default font.
struct Context<'a> {
    shared: &'a [Text],
    styles: &'a StyleTable,
    xfs: &'a [StyleId],
    theme: &'a [Rgb],
    default_font: &'a str,
}

fn read_sheet(xml: &str, sheet: &mut Sheet, cx: &Context) -> Result<(), String> {
    let xf = |i: Option<usize>| i.and_then(|i| cx.xfs.get(i)).copied().unwrap_or_default();
    let mut row: u32 = 0;
    let mut next_col: u32 = 0;
    let mut row_seen = false;
    let mut cell = CellState::default();
    let mut target = TextTarget::None;
    let mut in_is = false;
    let mut inline = Runs::default();
    let mut masters: HashMap<u32, (CellRef, String)> = HashMap::new();
    let mut arrays: Vec<(CellRef, Range)> = Vec::new();
    let mut heights: Vec<(u32, f32)> = Vec::new();
    let mut hidden_rows: Vec<u32> = Vec::new();
    let mut widths: Vec<(u32, f32)> = Vec::new();
    let mut hidden_cols: Vec<u32> = Vec::new();
    let mut row_levels: Vec<(u32, u8)> = Vec::new();
    let mut col_levels: Vec<(u32, u8)> = Vec::new();
    walk(xml, |ev| {
        if in_is {
            match ev {
                Ev::End("is") => {
                    in_is = false;
                    cell.inline = inline.finish();
                }
                ev => inline.feed(&ev, cx.theme, cx.default_font),
            }
            return Ok(());
        }
        match ev {
            Ev::Start(name, a) | Ev::Empty(name, a) => {
                let empty = matches!(ev, Ev::Empty(..));
                match name {
                    "tabColor" => sheet.tab_color = color_of(a, cx.theme, false),
                    "sheetView" => {
                        if a.flag("showGridLines") == Some(false) {
                            sheet.show_gridlines = false;
                        }
                    }
                    "pane" => {
                        if a.get("state").is_some_and(|s| s.starts_with("frozen")) {
                            let x: f64 = a.num("xSplit").unwrap_or(0.0);
                            let y: f64 = a.num("ySplit").unwrap_or(0.0);
                            if x > 0.0 || y > 0.0 {
                                sheet.freeze = Some(CellRef::new(y as u32, x as u32));
                            }
                        }
                    }
                    "sheetFormatPr" => {
                        if let Some(h) = a.num::<f64>("defaultRowHeight") {
                            sheet.rows.set_default_size(pt_to_px(h));
                        }
                        if let Some(w) = a.num::<f64>("defaultColWidth") {
                            sheet.cols.set_default_size(width_chars_to_px(w));
                        }
                    }
                    "col" => {
                        let lo = a.num::<u32>("min").unwrap_or(1).max(1) - 1;
                        let hi = (a.num::<u32>("max").unwrap_or(lo + 1).max(1) - 1).min(MAX_COLS - 1);
                        if let Some(w) = a.num::<f64>("width")
                            && a.flag("customWidth") != Some(false)
                        {
                            widths.extend((lo..=hi).map(|c| (c, width_chars_to_px(w))));
                        }
                        if a.flag("hidden") == Some(true) {
                            hidden_cols.extend(lo..=hi);
                        }
                        if let Some(level) = a.num::<u8>("outlineLevel").filter(|&l| l > 0) {
                            col_levels.extend((lo..=hi).map(|c| (c, level.min(7))));
                        }
                        let s = xf(a.num("style"));
                        if s != StyleId(0) {
                            for c in lo..=hi {
                                sheet.col_styles.insert(c, s);
                            }
                        }
                    }
                    "row" => {
                        row = match a.num::<u32>("r") {
                            Some(r) if r >= 1 => r - 1,
                            _ if row_seen => row + 1,
                            _ => 0,
                        };
                        row_seen = true;
                        next_col = 0;
                        if a.flag("customHeight") == Some(true)
                            && let Some(h) = a.num::<f64>("ht")
                        {
                            heights.push((row, pt_to_px(h)));
                        }
                        if a.flag("hidden") == Some(true) {
                            hidden_rows.push(row);
                        }
                        if let Some(level) = a.num::<u8>("outlineLevel").filter(|&l| l > 0) {
                            row_levels.push((row, level.min(7)));
                        }
                        if a.flag("customFormat") == Some(true) {
                            let s = xf(a.num("s"));
                            if s != StyleId(0) {
                                sheet.row_styles.insert(row, s);
                            }
                        }
                    }
                    "c" => {
                        let at = a.get("r").and_then(CellRef::parse).unwrap_or(CellRef::new(row, next_col));
                        next_col = at.col + 1;
                        cell = CellState { at, kind: a.get("t").unwrap_or("n").to_string(), style: xf(a.num("s")), ..CellState::default() };
                        if a.get("vm").is_some() {
                            keep::lose(&mut sheet.kept.lost, "Pictures placed in cells");
                        }
                        if empty {
                            finish_cell(sheet, &mut cell, cx, &mut masters);
                        }
                    }
                    "v" if !empty => target = TextTarget::V,
                    "f" => {
                        cell.has_f = true;
                        cell.f_kind = a.get("t").unwrap_or("normal").to_string();
                        cell.f_si = a.num("si");
                        // An array formula's other cells hold its results,
                        // which the recalculation spills there again.
                        if cell.f_kind == "array"
                            && let Some(r) = a.get("ref").and_then(Range::parse)
                            && r.area() > 1
                        {
                            arrays.push((cell.at, r));
                        }
                        if !empty {
                            target = TextTarget::F;
                        }
                    }
                    "is" if !empty => {
                        in_is = true;
                        inline = Runs::default();
                    }
                    "mergeCell" => {
                        if let Some(r) = a.get("ref").and_then(Range::parse)
                            && r.area() > 1
                        {
                            sheet.merges.push(r);
                        }
                    }
                    "autoFilter" => {
                        if let Some(r) = a.get("ref").and_then(Range::parse) {
                            sheet.filter = Some(AutoFilter::new(r));
                        }
                    }
                    _ => {}
                }
            }
            Ev::Text(t) => match target {
                TextTarget::V => cell.value.push_str(t),
                TextTarget::F => cell.formula.push_str(t),
                TextTarget::None => {}
            },
            Ev::End(name) => match name {
                "v" | "f" => target = TextTarget::None,
                "c" => finish_cell(sheet, &mut cell, cx, &mut masters),
                _ => {}
            },
        }
        Ok(())
    })?;
    for (anchor, r) in arrays {
        let spilled: Vec<CellRef> =
            sheet.cells_in(r).filter(|(c, cell)| *c != anchor && cell.formula.is_none()).map(|(c, _)| c).collect();
        for c in spilled {
            if let Some(mut cell) = sheet.get(c).cloned() {
                cell.value = Value::Empty;
                cell.rich = None;
                sheet.put(c, Some(cell));
            }
        }
    }
    sheet.rows.bulk(&heights, &hidden_rows);
    sheet.cols.bulk(&widths, &hidden_cols);
    sheet.kept.row_levels = row_levels;
    sheet.kept.col_levels = col_levels;
    Ok(())
}

/// Formula text as stored in a file, with the prefixes Excel writes for
/// functions newer than 2007 removed.
pub(crate) fn clean_formula(f: &str) -> String {
    f.replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "")
}

fn finish_cell(sheet: &mut Sheet, st: &mut CellState, cx: &Context, masters: &mut HashMap<u32, (CellRef, String)>) {
    let st = std::mem::take(st);
    if st.at.row >= MAX_ROWS || st.at.col >= MAX_COLS {
        return;
    }
    let v = st.value.trim();
    let mut rich = None;
    let value = match st.kind.as_str() {
        "s" => match v.parse::<usize>().ok().and_then(|i| cx.shared.get(i)) {
            Some((text, runs)) => {
                rich = runs.clone();
                Value::Text(text.clone())
            }
            None => Value::Empty,
        },
        "b" => Value::Bool(v == "1" || v.eq_ignore_ascii_case("true")),
        "e" => Value::Error(CellError::parse(v).unwrap_or(CellError::Value)),
        "str" => Value::Text(st.value.clone()),
        "inlineStr" => {
            rich = st.inline.1;
            Value::Text(st.inline.0)
        }
        _ => match v.parse::<f64>() {
            Ok(n) => Value::Number(n),
            Err(_) if v.is_empty() => Value::Empty,
            Err(_) => Value::Text(v.to_string()),
        },
    };
    let mut formula = None;
    if st.f_kind == "dataTable" {
        keep::lose(&mut sheet.kept.lost, "What-If Analysis data tables (saved as their values)");
    }
    if st.has_f {
        let text = clean_formula(st.formula.trim());
        if !text.is_empty() {
            if st.f_kind == "shared"
                && let Some(si) = st.f_si
            {
                masters.insert(si, (st.at, text.clone()));
            }
            formula = Some(text);
        } else if st.f_kind == "shared"
            && let Some((origin, src)) = st.f_si.and_then(|si| masters.get(&si))
        {
            formula = Some(adjust_for_copy(src, st.at.row as i64 - origin.row as i64, st.at.col as i64 - origin.col as i64));
        }
    }
    let rich = rich.filter(|_| formula.is_none()).map(|r| own_font_runs(r, cx.styles.get(st.style)));
    sheet.put(st.at, Some(Cell { value, formula, style: st.style, rich }));
}

/// Runs whose font is the cell's own are in the cell's font: what a run
/// without a font of its own is written as, read back as one.
fn own_font_runs(mut rich: Box<RichText>, cell: &Style) -> Box<RichText> {
    let own = RunFont {
        name: cell.font.clone(),
        size: cell.size,
        bold: cell.bold,
        italic: cell.italic,
        underline: cell.underline,
        strike: cell.strike,
        color: cell.color,
        script: Script::Baseline,
    };
    for r in &mut rich.runs {
        if r.font.as_ref() == Some(&own) {
            r.font = None;
        }
    }
    rich
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a hand-made .xlsx of the parts Excel writes but rust_xlsxwriter
    /// does not: shared formulas, theme colours, inline strings, prefixed
    /// future functions, and cells without an r attribute.
    fn excel_like_file(path: &Path) {
        use std::io::Write;
        let parts: [(&str, &str); 6] = [
            ("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><workbookPr date1904="0"/><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="0">Data!$A$1:$B$3</definedName><definedName name="Rate">Data!$A$1</definedName></definedNames></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/sharedStrings.xml", r#"<sst><si><t>plain</t></si><si><r><t>ri</t></r><r><t>ch</t></r><rPh><t>x</t></rPh></si></sst>"#),
            (
                "xl/styles.xml",
                r#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="0.000"/></numFmts><fonts><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><color theme="4" tint="0"/><name val="Calibri"/></font></fonts><fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor indexed="10"/></patternFill></fill></fills><borders><border/><border><left style="thin"><color auto="1"/></left></border></borders><cellXfs><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="164" fontId="1" fillId="2" borderId="1" applyNumberFormat="1"><alignment horizontal="center" wrapText="1"/></xf><xf numFmtId="14" fontId="0" fillId="0" borderId="0"/></cellXfs></styleSheet>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" state="frozen"/></sheetView></sheetViews><cols><col min="2" max="3" width="20.7109375" customWidth="1"/></cols><sheetData><row r="1" ht="30" customHeight="1"><c r="A1" s="1"><v>1.5</v></c><c r="B1"><f t="shared" ref="B1:B3" si="0">A1*2</f><v>3</v></c><c t="s"><v>0</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="B2"><f t="shared" si="0"/><v>4</v></c><c r="C2" t="s"><v>1</v></c></row><row r="3"><c r="A3" s="2"><v>45356</v></c><c r="B3"><f t="shared" si="0"/></c><c r="C3" t="inlineStr"><is><t>inline</t></is></c><c r="D3"><f>_xlfn.CONCAT("a","b")</f><v>ab</v></c><c r="E3" t="e"><v>#N/A</v></c><c r="F3" t="b"><v>1</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="E5:F6"/></mergeCells></worksheet>"#,
            ),
        ];
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, xml) in parts {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(xml.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn reads_what_excel_writes() {
        let dir = std::env::temp_dir().join(format!("aos-core-xlsx-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("excel.xlsx");
        excel_like_file(&path);
        let b = read(&path).unwrap();
        let c = |a: &str| CellRef::parse(a).unwrap();
        assert_eq!(b.sheet(0).name, "Data");
        assert_eq!(b.input_text(0, c("B2")), "=A2*2");
        assert_eq!(b.input_text(0, c("B3")), "=A3*2");
        assert_eq!(b.value(0, c("B3")), &Value::Number(90712.0));
        assert_eq!(b.value(0, c("C1")), &Value::Text("plain".into()));
        assert_eq!(b.value(0, c("C2")), &Value::Text("rich".into()));
        assert_eq!(b.value(0, c("C3")), &Value::Text("inline".into()));
        assert_eq!(b.input_text(0, c("D3")), "=CONCAT(\"a\",\"b\")");
        assert_eq!(b.value(0, c("E3")), &Value::Error(CellError::NA));
        assert_eq!(b.value(0, c("F3")), &Value::Bool(true));
        assert_eq!(b.view(0, c("A1")).text, "1.500");
        assert_eq!(b.view(0, c("A3")).text, "3/5/2024");
        let st = b.style_at(0, c("A1"));
        assert!(st.bold && st.wrap);
        assert_eq!(st.color, Some(0x4472C4));
        assert_eq!(st.fill, Some(0xFF0000));
        assert_eq!(st.h_align, HAlign::Center);
        assert_eq!(st.borders.left.style, BorderStyle::Thin);
        // Excel's file names Calibri as font 0, so Calibri is this workbook's
        // default, and a cell in it names no font of its own.
        assert_eq!(b.default_font(), "Calibri");
        assert_eq!(st.font, None);
        let s = b.sheet(0);
        assert_eq!(s.rows.size(0), 40.0);
        assert_eq!(s.cols.size(1), 145.0);
        assert_eq!(s.cols.size(3), 64.0);
        assert_eq!(s.freeze, Some(CellRef::new(1, 0)));
        assert_eq!(s.merges, vec![Range::parse("E5:F6").unwrap()]);
        assert_eq!(b.names().len(), 1);
        assert_eq!(b.names()[0].refers_to, "Data!$A$1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversions() {
        assert_eq!(width_chars_to_px(9.140625), 64.0);
        assert_eq!(width_chars_to_px(13.0), 91.0);
        assert_eq!(pt_to_px(15.0), 20.0);
        assert_eq!(apply_tint(0x4472C4, 0.0), 0x4472C4);
        assert_eq!(apply_tint(0x000000, 0.5), 0x808080);
        assert_eq!(apply_tint(0xFFFFFF, -0.5), 0x808080);
        assert_eq!(clean_formula("_xlfn.XLOOKUP(A1,B:B,C:C)"), "XLOOKUP(A1,B:B,C:C)");
    }
}
