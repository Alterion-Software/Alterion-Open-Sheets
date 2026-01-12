//! Who this application is, for the shell: Alterion Open Sheets.
//!
//! The launcher binary reads this same file (`aos-launcher` includes it by
//! path), so the editor and its splash cannot disagree about the name, the
//! version or the colour.

use alterion_shell::identity::{AppIdentity, DocumentType, LauncherArt};
use alterion_shell::launcher::{ACCENT_BRIGHT, INK, INK_FAINT, LINE, PAPER, colour, paint_rect};
use gpui::Window;

/// Open Sheets, as the shell knows it.
pub static IDENTITY: AppIdentity = AppIdentity {
    name: "Alterion Open Sheets",
    short: "Open Sheets",
    slug: "alterion-open-sheets",
    env_prefix: "AOS",
    url_scheme: "aos",
    registry_key: r"Software\Alterion\Open Sheets",
    gitlab_path: "alterion-software/alterion-open-sheets",
    // TODO: fill in the numeric id of alterion-software/alterion-open-sheets
    // once the project exists on GitLab (Settings, General, "Project ID").
    // While this is `None` every update check answers "off" and no request
    // is made at all.
    gitlab_project_id: None,
    gitlab_by_path: false,
    github_mirror: None,
    documents: &[
        DocumentType {
            ext: "xlsx",
            label: "Excel workbook",
            mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            opens: true,
            saves: true,
        },
        DocumentType { ext: "xlsm", label: "Excel macro-enabled workbook", mime: "application/vnd.ms-excel.sheet.macroEnabled.12", opens: true, saves: false },
        DocumentType { ext: "xls", label: "Excel 97-2003 workbook", mime: "application/vnd.ms-excel", opens: true, saves: false },
        DocumentType { ext: "ods", label: "OpenDocument spreadsheet", mime: "application/vnd.oasis.opendocument.spreadsheet", opens: true, saves: true },
        DocumentType { ext: "csv", label: "Comma separated values", mime: "text/csv", opens: true, saves: true },
        DocumentType { ext: "tsv", label: "Tab separated values", mime: "text/tab-separated-values", opens: true, saves: true },
    ],
    accent: ACCENT,
    launcher_art: LauncherArt { native: (320.0, 260.0), paint: paint_art },
    welcome: "Alterion Open Sheets is free, and every part of it stays free. Nothing is locked \
              behind a payment, nothing is limited or slowed down, and there is nothing to buy. \
              If it has been useful and you would like to help it keep being built, the ways to \
              do that are below.",
    version: env!("CARGO_PKG_VERSION"),
    changelog: include_str!("../../../CHANGELOG.md"),
};

/// The accent, the launcher's and the selected cell's in its drawing.
const ACCENT: u32 = 0x81b5b5;

/// How full each drawn row is, as a share of the columns it fills. The drawing
/// reads as a table with a ragged right edge rather than a solid block.
const FILLED: [usize; 9] = [4, 4, 3, 4, 2, 4, 3, 4, 1];

/// The spreadsheet art, scaled to `scale` of its native 320 x 260: a sheet with
/// a header row and column, a few rows of figures, a selected cell, and a
/// second sheet showing behind it.
pub fn paint_art(origin_x: f32, origin_y: f32, scale: f32, window: &mut Window) {
    let origin = (origin_x, origin_y);
    // The sheet behind, so the drawing reads as a workbook rather than a card.
    paint_rect(origin, scale, (72.0, 4.0, 216.0, 228.0), 4.0, colour(PAPER, 0.55), Some(colour(LINE, 0.8)), window);
    // The sheet itself.
    let (sheet_x, sheet_y, sheet_w, sheet_h) = (40.0, 20.0, 216.0, 228.0);
    paint_rect(origin, scale, (sheet_x, sheet_y, sheet_w, sheet_h), 4.0, colour(PAPER, 1.0), Some(colour(LINE, 1.0)), window);

    // A narrow row-number column, then four equal columns of figures.
    let heading_w = 22.0;
    let cell_w = (sheet_w - heading_w) / 4.0;
    let cell_h = 20.0;
    let top = sheet_y + 6.0;
    // The column heading band.
    paint_rect(origin, scale, (sheet_x + 1.0, top, sheet_w - 2.0, cell_h), 0.0, colour(INK, 0.05), None, window);
    for col in 0..4 {
        let x = sheet_x + heading_w + col as f32 * cell_w;
        paint_rect(origin, scale, (x + cell_w / 2.0 - 4.0, top + 8.0, 8.0, 4.0), 1.0, colour(INK_FAINT, 0.8), None, window);
    }
    for (row, filled) in FILLED.iter().enumerate() {
        let y = top + cell_h * (row as f32 + 1.0);
        // The row number.
        paint_rect(origin, scale, (sheet_x + 8.0, y + 8.0, 6.0, 4.0), 1.0, colour(INK_FAINT, 0.7), None, window);
        for col in 0..*filled {
            let x = sheet_x + heading_w + col as f32 * cell_w;
            // The first row is a header, brighter; figures sit right-aligned.
            let (share, tone) = if row == 0 {
                (0.7, colour(ACCENT_BRIGHT, 0.85))
            } else {
                (0.35 + 0.08 * ((row + col) % 4) as f32, colour(INK, 0.18 + 0.01 * row as f32))
            };
            let w = (cell_w - 12.0) * share;
            let x = if row == 0 { x + 6.0 } else { x + cell_w - 6.0 - w };
            paint_rect(origin, scale, (x, y + 8.0, w, 3.5), 1.0, tone, None, window);
        }
    }
    // The gridlines, faint, over the cells.
    for col in 0..5 {
        let x = sheet_x + heading_w + col as f32 * cell_w;
        paint_rect(origin, scale, (x, top, 0.75, cell_h * 10.0), 0.0, colour(LINE, 1.0), None, window);
    }
    for row in 0..11 {
        let y = top + cell_h * row as f32;
        paint_rect(origin, scale, (sheet_x + 1.0, y, sheet_w - 2.0, 0.75), 0.0, colour(LINE, 1.0), None, window);
    }
    // The selected cell, where the work has got to.
    let (sel_x, sel_y) = (sheet_x + heading_w + 2.0 * cell_w, top + cell_h * 5.0);
    paint_rect(origin, scale, (sel_x, sel_y, cell_w, cell_h), 1.0, colour(ACCENT, 0.12), Some(colour(ACCENT, 1.0)), window);
    paint_rect(origin, scale, (sel_x + cell_w - 3.0, sel_y + cell_h - 3.0, 5.0, 5.0), 0.0, colour(ACCENT, 1.0), None, window);
}

