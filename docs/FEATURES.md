# Features

Where Alterion Open Sheets stands against the everyday feature set of
Microsoft Excel, grouped by ribbon tab. This replaces the per-feature tables
of `EXCEL-PARITY.md`, which were written before the work packages landed;
that file is kept for its work package notes.

States:

- **done**: works the way Excel does for everyday use.
- **partial**: some of it is there; the note says what is missing.
- **missing**: not there.

Paths are relative to `crates/`. `app/` is `aos-app/src/`, `core/` is
`aos-core/src/`.

## File (Backstage)

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| New blank, New from template | done | `app/backstage.rs`, `core/templates.rs` | |
| Open .xlsx | done | `core/io/xlsx_read.rs` | Theme colours and tints resolved |
| Open .xls, .ods | partial | `core/io/calamine.rs` | Values and formulas only, no styles |
| Open .csv, .tsv | partial | `core/io/csv.rs` | Encoding and delimiter detected; dates and decimals read the US way |
| Save .xlsx | done | `core/io/xlsx_write.rs`, `core/io/keep.rs` | Unmodelled parts (images, sparklines) kept byte for byte |
| Save .ods | partial | `core/io/ods.rs` | Values, formulas, fonts, fills, borders, alignment, merges, sizes; number formats written as text only |
| Save .csv, .tsv | done | `core/io/csv.rs` | |
| Export PDF | done | `core/print.rs` (`export_pdf_named`) | Uses the sheet's page setup, header and footer |
| Print with preview | done | `core/print.rs`, `app/preview.rs`, `app/backstage.rs` | Paper, orientation, margins, scaling, centring; preview shows titles, headings, header and footer |
| Recent workbooks, pinning | done | `app/backstage.rs`, `app/welcome.rs` | |
| AutoRecover | done | `app/recovery.rs` | |
| Info page | partial | `app/backstage.rs` | Dropped-feature warnings; properties read-only |
| Protect workbook with password (encrypt) | done | `core/protect/crypt.rs` | |
| Options | partial | `app/settings.rs` | General, Display, Advanced, Account, Keyboard; no Formulas page |
| Account | done | `app/account.rs`, `app/cloud/` | |
| Share, co-authoring, version history | missing | | |

## Home

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Cut, Copy, Paste | done | `app/clipboard.rs` | |
| Paste Special, Paste Link | done | `app/clipboard.rs`, `core/paste.rs` | Values, formats, transpose, skip blanks, operations |
| Format Painter | done | `app/clipboard.rs` | Double click locks it on |
| Font, size, bold, italic, underline, strike | done | `app/ribbon.rs` | |
| Borders | done | `app/ribbon.rs`, `app/dialogs/formatcells.rs` | Presets, and More Borders for line style, colour, outline and inside edges; no Draw Borders pen |
| Fill and font colour | done | `app/ribbon.rs`, `app/dialogs/formatcells.rs` | Palette, and More Colours for any #RRGGBB |
| Alignment, indent, wrap | done | `app/ribbon.rs`, `app/grid.rs` | |
| Merge & Center, Merge Across, Merge Cells, Unmerge | done | `app/state.rs`, `app/ribbon.rs` | |
| Orientation (rotated text) | missing | | gpui draws no rotated text; the angle is not kept either |
| Number format box, decimals | done | `core/numfmt.rs` | |
| Format Cells dialog | done | `app/dialogs/formatcells.rs` | Number, Alignment, Font, Border, Fill, Protection; applies only what changed |
| Conditional Formatting | done | `core/rules.rs`, `app/rules.rs` | Icon sets drawn as a coloured dot |
| Format as Table | done | `app/tables.rs`, `core/table.rs` | |
| Cell Styles | missing | | |
| Insert and delete rows, columns, sheets | done | `core/structure.rs` | |
| Insert and delete shifted cells | done | `core/structure.rs` (`insert_cells`, `delete_cells`) | Shift down, right, up, left; references follow |
| Row height, column width, hide, unhide | done | `app/dialogs.rs` | |
| AutoFit column | done | `app/grid.rs` | |
| AutoFit row | done | `app/grid.rs` (`autofit_rows`) | Wrapped text counted by the lines it takes |
| AutoSum | done | `core/edit.rs` | |
| Fill Down, Right, series | done | `core/edit.rs` | |
| Flash Fill | missing | | |
| Clear | done | `core/edit.rs` | Clear All also removes notes, threads and links |
| Sort and Filter | done | `core/data.rs`, `app/filter.rs`, `app/dialogs/sort.rs` | Multi-key sort, filter drop-downs |
| Find, Replace, Go To | done | `app/dialogs.rs` | |
| Go To Special | done | `app/dialogs/gotospecial.rs`, `app/state.rs` | Notes, constants, formulas, errors, blanks, current region, last cell, visible cells |

## Insert

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Table | done | `app/tables.rs` | |
| PivotTable | done | `core/pivot.rs`, `app/dialogs/pivot.rs`, `app/pivotpane.rs` | Rows, columns, values (Sum, Count, Average, Max, Min, Product, Count Numbers), filters, grand totals, refresh; report saved as cells, no pivot parts in .xlsx; fields set in a dialog, not a drag pane |
| Charts | partial | `core/chart/`, `app/chart/` | Column, bar, line, area, pie, doughnut, scatter |
| Pictures, shapes, icons | missing | `core/io/keep.rs` | Kept on round trip, not shown |
| Sparklines | missing | | Kept on round trip |
| Hyperlink | done | `core/notes.rs`, `app/notes.rs` | Ctrl+K dialog and `HYPERLINK()`; links saved to .xlsx |
| Comments and notes | done | `core/notes.rs`, `app/notes.rs` | Follow cut, sort, fill and clear |
| Header & Footer | done | `app/pagelayout.rs`, `app/dialogs/pagesetup.rs` | |
| Function | done | `app/dialogs/names/function.rs` | |
| Symbols, equations, text box | missing | | |

## Page Layout

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Margins (presets and custom) | done | `app/pagelayout.rs`, `core/print.rs` | |
| Orientation, paper size | done | as above | Letter, Legal, Tabloid, Executive, A3, A4, A5 |
| Print Area set and clear | done | as above | Saved as `_xlnm.Print_Area` |
| Breaks: insert, remove, reset | done | as above | |
| Print Titles | done | as above | Saved as `_xlnm.Print_Titles` |
| Page Setup dialog | done | `app/dialogs/pagesetup.rs` | Page, Margins, Header/Footer, Sheet |
| Scale to Fit (width, height, scale) | done | `core/print.rs` (`paginate`) | |
| Sheet Options (gridlines, headings, view and print) | done | `app/pagelayout.rs` | |
| Themes | missing | | |

## Formulas

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| References, operators, errors | done | `core/formula/` | |
| Function library | partial | `core/formula/{functions,stats,text_more,array}.rs` | 391 functions; no LET, LAMBDA, CELL, INFO |
| Array constants | done | `core/formula/parser.rs` | |
| Dynamic arrays, spill | done | `core/formula/array.rs`, `core/book.rs` | Results spill, #SPILL! when blocked; saved as dynamic array formulas |
| Structured references | done | `core/formula/structured.rs` | `Table1[Col]` and bare `[@Col]` |
| Defined names, Name Manager | done | `app/dialogs/names.rs` | |
| Autocomplete and argument tips | done | `app/autocomplete.rs` | |
| Trace, Evaluate Formula, Watch, Error Checking | done | `app/audit.rs` | |
| Calculate Now | done | `core/book.rs` | |
| Manual calculation, iterative calculation | done | `core/book.rs` (`CalcOptions`), `app/ribbon.rs` | Calculation Options menu; status bar says Calculate; saved in `calcPr` |

## Data

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Sort, Filter, Clear, Reapply | done | `core/data.rs`, `app/filter.rs` | |
| Text to Columns | done | `core/data.rs` | |
| Remove Duplicates | done | `core/data.rs` | |
| Data Validation | done | `core/rules.rs` | Paste skips the check |
| Advanced Filter | missing | | |
| Group, Ungroup, Subtotal, Show/Hide Detail | partial | `core/outline.rs`, `app/outline.rs`, `app/dialogs/subtotal.rs` | Levels saved to .xlsx and under undo; no outline bar with +/- beside the headings, levels are shown from the ribbon |
| Goal Seek | done | `core/whatif.rs`, `app/dialogs/goalseek.rs` | Secant search, 100 tries, one undo step |
| Scenario Manager, Data Table | missing | | Data tables in files are kept as values |
| Consolidate, Forecast, Power Query | missing | | |

## Review

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Spelling | done | `app/review.rs` | |
| Workbook Statistics, Accessibility | done | `app/review.rs` | |
| Comments and notes | done | `app/notes.rs` | |
| Protect Sheet | done | `core/protect.rs`, `app/state.rs` (`allowed`) | Typing, paste, clear, format, insert, delete, sort, filter checked |
| Protect Workbook | done | `app/review.rs`, `app/state.rs` | Add, delete and move sheet refused when structure is locked |
| Allow Edit Ranges | done | `app/dialogs/protect.rs` | |
| Track Changes | missing | | |

## View

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| Normal, Page Break Preview | done | `app/pagelayout.rs` | Breaks drawn over the grid; unprinted cells shaded |
| Page Layout view | missing | | |
| Gridlines, formula bar, headings | done | `app/ribbon.rs` | |
| Zoom, 100% | done | `app/state.rs` | |
| Zoom to Selection | done | `app/state.rs` | |
| Freeze Panes | done | `app/grid.rs` | |
| Split, New Window, Arrange | missing | | |
| Light and dark theme | done | `app/theme.rs` | |

## Grid and cells

| Feature | State | Owner | Note |
| --- | --- | --- | --- |
| 1,048,576 x 16,384 grid | done | `app/grid.rs` | |
| Keyboard navigation and selection | done | `app/grid.rs` | |
| Undo and redo | done | `core/book.rs` | |
| Status bar aggregates | done | `app/workspace.rs` | |
| Context menus | done | `app/contextmenu.rs` | |
| In-cell rich text | partial | `core/rich.rs`, `app/grid.rs` (`shape_rich`) | Read, written and painted (font, bold, italic, colour, underline per run); runs cannot be edited, typing replaces them |

## Counts

| State | Rows |
| --- | --- |
| done | 78 |
| partial | 9 |
| missing | 14 |
