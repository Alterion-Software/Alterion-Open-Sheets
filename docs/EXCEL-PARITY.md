# Excel parity

This is where Alterion Open Sheets 0.1.0-alpha stands against Microsoft Excel,
one feature at a time. Each row is marked as follows:

- **Done**: works the way Excel does for everyday use.
- **Partial**: some of it is there. The note says which part is missing.
- **Missing**: not there at all.

The evidence column names the file that does the work. Paths are relative to
`crates/`.

## File tab (Backstage)

| Feature | State | Evidence |
| --- | --- | --- |
| New blank workbook | Done | `aos-app/src/state.rs` (`new_workbook`), `aos-app/src/backstage.rs` |
| New from template | Done | `aos-core/src/templates.rs`, `aos-app/src/backstage.rs` |
| Open .xlsx | Done | `aos-core/src/io/xlsx_read.rs` |
| Open .xls, .ods | Partial | `aos-core/src/io/calamine.rs` reads values and formulas only. Styles are lost. |
| Open .csv / .tsv | Partial | `aos-core/src/io/csv.rs`. The delimiter and the encoding are detected, but dates and decimals are always read as US formats. |
| Save .xlsx | Done | `aos-core/src/io/xlsx_write.rs` |
| Save .ods | Partial | `aos-core/src/io/ods.rs` writes values, formulas, bold, italic and column widths only. |
| Save .csv / .tsv | Done | `aos-core/src/io/csv.rs`, `aos-app/src/state.rs` (`export_delimited`) |
| Recent workbooks | Done | `aos-app/src/state.rs` (recent.json), `aos-app/src/welcome.rs`, `aos-app/src/backstage.rs` |
| Info page | Partial | `aos-app/src/backstage.rs`. It has no document properties editor and no Inspect Workbook. |
| Print with preview | Partial | `aos-core/src/print.rs`, `aos-app/src/preview.rs`, `aos-app/src/backstage.rs`. There are no headers or footers, no print titles, and no page break preview. The PDF uses only Helvetica, so characters outside WinAnsi print as `?`. |
| Export PDF | Done | `aos-core/src/print.rs` (`export_pdf`) |
| Options | Partial | `aos-app/src/backstage.rs`, `aos-app/src/settings.rs`. It covers General, Display, Advanced, Account and Keyboard only. |
| Account (sign in) | Done | `aos-app/src/account.rs`, `aos-app/src/cloud/` |
| AutoRecover | Done | `aos-app/src/recovery.rs` |
| Share and co-authoring | Missing | |
| Version history | Missing | |

## Home tab

| Feature | State | Evidence |
| --- | --- | --- |
| Cut, Copy, Paste (system clipboard as TSV) | Done | `aos-app/src/workspace.rs` (`copy`, `paste`), `aos-core/src/edit.rs` |
| Paste Special | Missing | |
| Format Painter | Missing | |
| Font family and size | Done | `aos-app/src/ribbon.rs` (`font_boxes`) |
| Bold, Italic, Underline, Strikethrough | Done | `aos-app/src/state.rs`, `aos-app/src/grid.rs` |
| Borders | Partial | `aos-app/src/state.rs` (`borders`). It has presets only: no line style picker and no Draw Borders. |
| Fill colour, Font colour | Partial | `aos-app/src/ribbon.rs` (`colour_button`). It has a fixed palette and no More Colours. |
| Vertical and horizontal alignment, indent | Done | `aos-app/src/ribbon.rs`, `aos-app/src/grid.rs` |
| Wrap Text | Done | `aos-app/src/grid.rs` (`wrap`) |
| Merge and Center | Partial | `aos-app/src/state.rs` (`merge_and_centre`). There is no Merge Across and no Merge Cells without centring. |
| Orientation (rotated text) | Missing | |
| Number format box and presets | Done | `aos-app/src/ribbon.rs` (`NUMBER_FORMATS`), `aos-core/src/numfmt.rs` |
| Increase and Decrease Decimal | Done | `aos-app/src/state.rs` (`step_decimals`) |
| Conditional Formatting | Missing | |
| Format as Table | Missing | |
| Cell Styles | Missing | |
| Insert and delete rows, columns, sheets | Done | `aos-core/src/structure.rs`, `aos-app/src/ribbon.rs` |
| Insert and delete shifted cells | Missing | Only whole rows and whole columns are supported. |
| Row height, column width, hide and unhide | Done | `aos-app/src/dialogs.rs`, `aos-app/src/state.rs` |
| AutoFit column (double click) | Done | `aos-app/src/grid.rs` (`autofit_col`) |
| AutoFit row | Missing | |
| AutoSum (Sum, Average, Count, Max, Min) | Done | `aos-core/src/edit.rs` (`autosum`) |
| Fill Down, Fill Right, fill handle series | Done | `aos-core/src/edit.rs` (`fill`), `aos-app/src/grid.rs` |
| Flash Fill | Missing | |
| Clear (All, Formats, Contents) | Done | `aos-core/src/edit.rs` (`clear`) |
| Sort and Filter | Partial | `aos-core/src/edit.rs`. Sort works on one key from the dialog and on several keys in the core. The filter drop-down is in the core (`filter_values`, `apply_filter`) but has no UI yet. |
| Find, Replace, Go To | Done | `aos-app/src/dialogs.rs`, `aos-core/src/edit.rs` (`find`, `replace_all`) |
| Go To Special | Missing | |

## Insert tab

| Feature | State | Evidence |
| --- | --- | --- |
| Rows, Columns, Sheet | Done | `aos-app/src/ribbon.rs` (`insert_tab`) |
| Function | Done | `aos-app/src/dialogs.rs` (`insert_function`) |
| PivotTable | Missing | |
| Tables | Missing | |
| Pictures, Shapes, Icons, SmartArt | Missing | |
| Charts | Missing | |
| Sparklines | Missing | |
| Slicers, Timeline | Missing | |
| Hyperlinks | Missing | |
| Text Box, Header and Footer, WordArt | Missing | |
| Symbols, Equations | Missing | |

## Page Layout tab

| Feature | State | Evidence |
| --- | --- | --- |
| Paper size, orientation, margins | Partial | `aos-core/src/print.rs` (`PrintSetup`). These are set on the Print page only. There is no Page Layout tab. |
| Print area | Partial | `aos-core/src/print.rs` (`area`). The core supports it, but no command sets it. |
| Print titles, breaks, background | Missing | |
| Scale to fit | Partial | `aos-core/src/print.rs` (`fit_width`) |
| Themes | Missing | |

## Formulas tab and the formula engine

| Feature | State | Evidence |
| --- | --- | --- |
| A1 references, absolute and mixed, ranges, whole rows and columns | Done | `aos-core/src/formula/lexer.rs`, `aos-core/src/formula/parser.rs` |
| Sheet references, quoted names | Done | `aos-core/src/formula/parser.rs` |
| Excel operator precedence, %, &, comparisons, unary minus | Done | `aos-core/src/formula/parser.rs`, `aos-core/src/formula/eval.rs` |
| Errors #DIV/0!, #VALUE!, #REF!, #NAME?, #N/A, #NUM!, #NULL! | Done | `aos-core/src/value.rs`, `aos-core/src/formula/eval.rs` |
| Dependency graph, incremental recalculation | Done | `aos-core/src/calc.rs` |
| Circular reference detection | Done | `aos-core/src/calc.rs` |
| Iterative calculation | Missing | |
| References that follow inserted and deleted rows, columns and sheets | Done | `aos-core/src/formula/rewrite.rs`, `aos-core/src/structure.rs` |
| Defined names | Partial | `aos-core/src/edit.rs` (`define_name`), `aos-app/src/dialogs.rs`. There is no Name Manager for editing or deleting names. |
| Function library | Partial | `aos-core/src/formula/functions.rs`. 136 functions exist, and Excel has about 500. |
| Math: SUM, AVERAGE, MIN, MAX, COUNT, COUNTA, COUNTBLANK, ROUND family, INT, MOD, ABS, POWER, SQRT, RAND, RANDBETWEEN | Done | `aos-core/src/formula/functions.rs` |
| Conditional aggregates: SUMIF(S), COUNTIF(S), AVERAGEIF(S) with wildcards | Done | `aos-core/src/formula/criteria.rs` |
| Logical: IF, IFS, IFERROR, AND, OR, NOT, XOR | Done | `aos-core/src/formula/functions.rs` |
| Lookup: VLOOKUP, HLOOKUP, XLOOKUP, INDEX, MATCH, XMATCH, CHOOSE | Done | `aos-core/src/formula/functions.rs` |
| Text: LEN, LEFT, RIGHT, MID, UPPER, LOWER, PROPER, TRIM, CONCAT, TEXTJOIN, SUBSTITUTE, FIND, SEARCH, TEXT, VALUE | Done | `aos-core/src/formula/functions.rs` |
| Date: TODAY, NOW, DATE, YEAR, MONTH, DAY, WEEKDAY, EDATE, EOMONTH, NETWORKDAYS, including the 1900 leap year quirk | Done | `aos-core/src/date.rs`, `aos-core/src/formula/functions.rs` |
| Financial: PMT, FV, PV, NPV, IRR, RATE | Done | `aos-core/src/formula/functions.rs` |
| Statistical (MEDIAN, STDEV, VAR, LARGE, SMALL, RANK, MAXIFS, MINIFS) | Partial | `aos-core/src/formula/functions.rs`. PERCENTILE, QUARTILE, MODE, CORREL and the distributions are missing. |
| Information and reference (IS*, ROW, COLUMN, INDIRECT, OFFSET) | Partial | `aos-core/src/formula/functions.rs`. INDIRECT and OFFSET are not volatile, and CELL and INFO are missing. |
| Space intersection operator, array constants {...} | Missing | |
| Dynamic arrays and spill (FILTER, SORT, UNIQUE, SEQUENCE) | Missing | |
| LET, LAMBDA | Missing | |
| Formula point mode, coloured reference boxes | Done | `aos-app/src/editing.rs`, `aos-app/src/grid.rs` |
| Function autocomplete while typing | Missing | |
| Show Formulas | Done | `aos-app/src/ribbon.rs`, `aos-app/src/grid.rs` |
| Trace Precedents and Dependents, Evaluate Formula, Watch Window | Missing | |
| Calculate Now (F9) | Done | `aos-core/src/book.rs` (`recalc_all`) |
| Manual calculation mode | Missing | |

## Number formats

| Feature | State | Evidence |
| --- | --- | --- |
| General, including Excel's 11 significant digit display rule | Done | `aos-core/src/numfmt.rs` |
| 0.00, #,##0, percent, scientific, fractions | Done | `aos-core/src/numfmt.rs` |
| Currency and accounting, with padding and literals | Done | `aos-core/src/numfmt.rs` |
| Dates and times, elapsed [h]:mm | Done | `aos-core/src/numfmt.rs` |
| Sections ;;; with colours and conditions | Done | `aos-core/src/numfmt.rs` |
| Typed input recognition (12%, $1,234.50, 1/2/2024, TRUE) | Done | `aos-core/src/input.rs` |
| Locale-specific formats | Missing | |

## Data tab

| Feature | State | Evidence |
| --- | --- | --- |
| Sort A to Z, Z to A, Sort dialog | Partial | `aos-app/src/dialogs.rs` (`sort`). The dialog takes a single key. |
| AutoFilter | Partial | `aos-core/src/edit.rs`. The range can be switched on and off, but there is no drop-down UI. |
| Advanced Filter | Missing | |
| Text to Columns | Missing | |
| Remove Duplicates | Missing | |
| Data Validation | Missing | |
| Consolidate, Relationships | Missing | |
| What-If Analysis (Goal Seek, Scenario Manager, Data Table) | Missing | |
| Forecast Sheet | Missing | |
| Group, Ungroup, Subtotal (outline) | Missing | |
| Get and Transform (Power Query) | Missing | |
| External connections | Missing | |

## Review tab

| Feature | State | Evidence |
| --- | --- | --- |
| Spelling | Missing | |
| Comments and Notes | Missing | |
| Protect Sheet, Protect Workbook | Missing | |
| Track Changes | Missing | |

## View tab

| Feature | State | Evidence |
| --- | --- | --- |
| Gridlines, Formula Bar, Headings | Done | `aos-app/src/ribbon.rs` (`view_tab`) |
| Zoom, zoom to 100% | Done | `aos-app/src/state.rs`, `aos-app/src/grid.rs` |
| Zoom to Selection | Missing | |
| Freeze Panes, Top Row, First Column | Done | `aos-app/src/grid.rs`, `aos-core/src/sheet.rs` (`freeze`) |
| Split | Missing | |
| New Window, Arrange, side by side | Missing | |
| Page Break Preview, Page Layout view | Missing | |
| Custom Views | Missing | |
| Dark and light theme | Done | `aos-app/src/theme.rs` |

## Grid and editing

| Feature | State | Evidence |
| --- | --- | --- |
| Virtualised grid, 1,048,576 x 16,384 | Done | `aos-app/src/grid.rs`, `aos-core/src/sheet.rs` (`Axis`) |
| Selection: cell, range, Ctrl multi-range, whole row and column, select all | Done | `aos-app/src/state.rs`, `aos-app/src/grid.rs` |
| Keyboard: arrows, Tab, Enter, Ctrl+arrows, Ctrl+Home and End, Page Up and Down, Shift extend | Done | `aos-app/src/grid.rs` (`bindings`), `aos-core/src/sheet.rs` (`edge`) |
| F2 edit, type to replace, Ctrl+Enter fills the selection | Done | `aos-app/src/editing.rs` |
| Fill handle drag | Done | `aos-app/src/grid.rs`, `aos-core/src/edit.rs` (`fill`) |
| Column and row resize by drag | Done | `aos-app/src/grid.rs` |
| Sheet tabs: add, rename, delete, reorder, tab colour display | Done | `aos-app/src/sheettabs.rs` |
| Undo and redo as reversible patches | Done | `aos-core/src/book.rs`, `aos-core/src/edit.rs` |
| Status bar Sum, Average and Count | Done | `aos-app/src/workspace.rs` |
| Right-click menus | Done | `aos-app/src/contextmenu.rs` |
| In-cell rich text (mixed fonts in one cell) | Missing | |

## Charts, pivot tables and other objects

| Feature | State | Evidence |
| --- | --- | --- |
| Charts (every type) | Missing | |
| PivotTables and PivotCharts | Missing | |
| Conditional formatting (rules, data bars, colour scales, icon sets) | Missing | |
| Data validation (lists, ranges, input messages) | Missing | |
| Tables (structured references, banding, totals row) | Missing | |
| Sparklines | Missing | |
| Pictures and shapes | Missing | |
| Macros (VBA) | Missing | VBA is not planned. A script language is a later question. |
| Comments and notes | Missing | |
| Hyperlinks | Missing | |
| Protection | Missing | |

## File fidelity (.xlsx)

| Feature | State | Evidence |
| --- | --- | --- |
| Values, formulas, cached results | Done | `aos-core/src/io/xlsx_read.rs`, `aos-core/src/io/xlsx_write.rs` |
| Fonts, fills, borders, alignment, number formats | Done | `aos-core/src/io/xlsx_read.rs` (own styles reader), `aos-core/src/io/xlsx_write.rs` |
| Column widths, row heights, hidden rows and columns | Done | as above |
| Merged cells, frozen panes, defined names, tab colour, gridlines | Done | as above |
| Shared formulas on read | Done | `aos-core/src/io/xlsx_read.rs` |
| Theme colours and tints | Partial | `aos-core/src/io/xlsx_read.rs`. Only the standard Office palette is resolved. |
| Charts, pivots, conditional formats, validation, comments, images | Missing | These are dropped on save. That is a data-loss risk for files made in Excel, and the Info page should warn about it. |
| .xlsm, .xlsb | Missing | |

## Counts

| State | Rows |
| --- | --- |
| Done | 67 |
| Partial | 20 |
| Missing | 64 |

## Work packages

Each package owns its files outright, so separate agents can work in
parallel without editing the same file. A package that needs a change
outside its files asks the owner for it.

**WP1: conditional formatting and data validation (core)**

- Owns the new file `aos-core/src/rules.rs`.
- Owns the new file `aos-core/src/io/xlsx_rules.rs`. It reads and writes `<conditionalFormatting>` and `<dataValidations>`.
- Adds the rule model, the rule evaluation, and validation checks for `set_input`.

**WP2: the filter drop-down, Sort dialog keys, and Remove Duplicates**

- Owns the new file `aos-app/src/filter.rs`, which is the column drop-down UI.
- Owns the new file `aos-core/src/data.rs`, which holds Remove Duplicates, Text to Columns and multi-key sort helpers.
- Reaches the dialog through a new `dialogs/sort.rs` submodule.

**WP3: charts**

- Owns the new folders `aos-core/src/chart/` and `aos-app/src/chart/`.
- Covers the chart model, xlsx `drawingML` read and write, and painting on a canvas overlay.

**WP4: pivot tables**

- Owns the new file `aos-core/src/pivot.rs`.
- Owns the new file `aos-app/src/pivotpane.rs`.

**WP5: function library breadth**

- Owns the new files `aos-core/src/formula/stats.rs`, `aos-core/src/formula/text_more.rs` and `aos-core/src/formula/array.rs`.
- Covers the statistical and engineering functions, the remaining text functions, and dynamic arrays with spill.
- Leaves only a registration line in `functions.rs`.

**WP6: tables and structured references**

- Owns the new file `aos-core/src/table.rs`.
- Owns the new file `aos-core/src/formula/structured.rs`.

**WP7: comments, notes and hyperlinks**

- Owns the new file `aos-core/src/notes.rs`.
- Owns the new file `aos-app/src/notes.rs`, which draws the corner marks and the hover card.

**WP8: page layout**

- Owns `aos-core/src/print.rs` and the new file `aos-app/src/pagelayout.rs`.
- Covers the Page Layout ribbon tab, headers and footers, print titles, page breaks and Page Break Preview.

**WP9: protection and Review**

- Owns the new file `aos-core/src/protect.rs`.
- Owns the new file `aos-app/src/review.rs`.
- Covers sheet and workbook protection with xlsx hashes, plus spelling over cell text.

**WP10: formula authoring aids**

- Owns the new file `aos-app/src/autocomplete.rs`.
- Owns the new file `aos-app/src/audit.rs`.
- Covers function autocomplete and argument tips in the editor, Trace Precedents and Dependents arrows, Evaluate Formula, and the Name Manager dialog.

**WP11: file fidelity**

- Owns `aos-core/src/io/xlsx_read.rs`, `aos-core/src/io/xlsx_write.rs` and `aos-core/src/io/ods.rs`.
- Covers theme colours and tints, rich text runs, keeping unknown parts on round trip, .xlsm with the macros kept as opaque data, and the Info page warning about dropped features.

**WP12: Paste Special, Format Painter and the clipboard**

- Owns the new file `aos-app/src/clipboard.rs`, which takes over `copy` and `paste` from `workspace.rs`.
- Owns the new file `aos-core/src/paste.rs`.
- Covers Paste Values, Formats, Transpose and Skip Blanks, an HTML clipboard flavour for rich paste from Excel, and Format Painter.

## P0 handoff

P0 made every change the work packages would otherwise need in shared
files, so each package edits only its own. Nothing a user sees has changed:
every hook below is a stub that does nothing, every new ribbon slot is empty
(and an empty group or tab is not drawn), every new key is unbound, and the
Page Layout and Review tabs stay hidden until their package is ready.

### Rules for every package

- Edit only your own files (listed below). The shared files are the lead's:
  `aos-core`: `book.rs`, `sheet.rs`, `lib.rs`, `edit.rs`, `structure.rs`,
  `decor.rs`, `io/parts.rs`, `io/mod.rs`, `formula/functions.rs` (the
  `TABLES` list), `formula/lexer.rs`, `formula/parser.rs`, `formula/eval.rs`,
  `calc.rs`. `aos-app`: `state.rs`, `ribbon.rs`, `workspace.rs`, `grid.rs`,
  `dialogs.rs`, `keymap.rs`, `contextmenu.rs`, `editing.rs`, `backstage.rs`,
  `main.rs`. If you need a change there, write it in your report under
  "Hooks": file, place, exact code.
- A stub's signature is a contract. Fill in the body; if the signature has
  to change, ask under "Hooks".
- When your package is ready to be seen, set your module's `READY` to true.
  That binds your keys (Excel's defaults, already chosen in `keymap.rs`),
  lists them on the Keyboard page and, for WP8 and WP9, shows your tab.
- A `Ui` struct in your app file is your state between frames. It lives in
  `AppState::features` and is reset when another workbook is opened. Read it
  in your hooks (most are handed it); write it with
  `shared.state.edit(cx, |s| s.features.<yours> ...)`.

### How to make an undoable edit

Every edit is one undo step per user action, and every model field below is
under undo. From the interface:

```rust
shared.state.edit(cx, |s| {
    let sheet = s.sheet;
    s.apply(|book| {
        // anything here, any number of edits: one undo step
        book.edit_meta(sheet, |m| m.notes.notes.insert(cell, note));
        book.set_input(sheet, cell, "=SUM(A1:A3)")
    })
});
```

- `AppState::apply(f: impl FnOnce(&mut Book) -> R) -> R`: runs `f` inside
  `Book::transaction`, so however many edits it makes undo takes them back
  together, and drops the copy marquee as every edit does.
- `Book::transaction(f: impl FnOnce(&mut Book) -> R) -> R`: one undo step;
  each edit inside recalculates as it goes, so a later one sees an earlier
  one's results. Nests.
- `Book::edit_meta(sheet: usize, f: impl FnOnce(&mut SheetMeta))`: change
  anything a sheet holds besides its cells (its `rules`, `tables`, `notes`,
  `drawings`, `pivots`, `protection`, `print`, sizes, merges, filter).
  Records nothing when `f` changes nothing.
- `Book::edit_parts(f: impl FnOnce(&mut BookParts))`: workbook protection
  and pivot caches.
- `Book::edit_cells(sheet: usize, cells: Vec<(CellRef, Option<Cell>)>)`:
  put cells as given (None removes), recalculating what depends on them. For
  rich text, pasted values, pivot output.
- Inside `aos-core` a package may also use the crate's own `exec_meta`,
  `exec_cells` and `commit(structural)` in an `impl Book` block in its own
  file, as `edit.rs` does.
- Things a file has that nobody edits (`Book::kept`, `Sheet::kept`) are not
  under undo.

### Shared machinery P0 added

- `aos-core/src/decor.rs`: `Decoration` and `Book::decoration(sheet, c)`.
  The grid asks it for every visible cell and paints `fill`, `color`,
  `bold`/`italic`/`underline`/`strike`, `bar` (a data bar), `icon` (a dot),
  and `corner` (a note's triangle). Packages fill it in from their
  `decorate` function: tables first, then rules, then notes.
- `aos-core/src/io/parts.rs`: the .xlsx hooks. Reading: after a worksheet's
  cells, each package's `read_xlsx(src: &mut SheetSource, sheet: &mut Sheet)
  -> Result<(), String>` with `src.xml` (the worksheet part), `src.path`,
  `src.part(name)` (any other part) and `src.rels()` (id to (type, part
  name)); after the sheets, `read_book`'s hooks with a `BookSource`.
  Writing: after a worksheet's cells, each package's `write_xlsx(sheet:
  &Sheet, ws: &mut rust_xlsxwriter::Worksheet) -> Result<(), XlsxError>`; on
  the finished archive, `patch_xlsx(book, files: &mut Vec<(String,
  Vec<u8>)>)` for packages whose `wants_patch(book)` is true (the 1904 flag
  moved here too).
- `SheetPart` (`sheet.rs`, crate-private): `shift(rows, at, count, insert)`
  and `rewrite(home, edit)`. Called for `rules`, `tables`, `notes`,
  `drawings`, `pivots` and `print` on every row or column insertion and
  deletion and on every formula rewrite (rows, columns, sheet renamed or
  deleted). Override them in your file so your ranges and formulas follow
  the sheet; use `formula::rewrite::rewrite(src, home, edit)` for formulas.
- `aos-app`: `ribbon::Slot` and `ribbon::Kit`, `contextmenu::Rows` (`item`,
  `action`, `separator`, `header`), `grid::Frame` (`local`, `rect_of`,
  `col_at`, `row_at`: positions relative to the grid), the dialog registry
  (`dialogs::Panel`, `dialogs::PANELS`, `dialogs::panel_change`,
  `DialogHost::input`, `ok_button`, `cancel_button`, `shared`;
  `dialogs/sort.rs` is the worked example), `state::Features`,
  `keymap::Action::available`.

Common hook signatures in `aos-app` (each package has only the ones listed
for it):

```rust
pub const READY: bool;
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement>;
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App);
pub fn paint_overlay(ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App);
pub fn mouse_down(shared: &Shared, frame: &Frame, x: f32, y: f32, window: &mut Window, cx: &mut App) -> bool; // true: taken
pub fn run(shared: &Shared, action: Action, window: &mut Window, cx: &mut App);
// dialogs/<file>.rs
pub const KEY: &str;
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel>;
```

A dialog opens with `s.dialog = Some(Dialog::Panel { key: KEY, arg })`.

### WP1: conditional formatting and data validation

- Files: `aos-core/src/rules.rs`, `aos-core/src/io/xlsx_rules.rs`,
  `aos-app/src/rules.rs` (added by P0: the ribbon), `aos-app/src/dialogs/rules.rs`.
- Model: `Sheet::rules: SheetRules { conditional: Vec<ConditionalFormat>,
  validations: Vec<Validation> }` (`SheetMeta::rules`). The rule types are
  yours to fill in.
- Core hooks: `rules::decorate(book: &Book, sheet: usize, c: CellRef, out:
  &mut Decoration)`; `rules::validate(book: &Book, sheet: usize, c: CellRef,
  cell: &Cell) -> Result<(), String>`, called for typing (not pasting) before
  the entry is written, the error refusing it; `impl SheetPart for
  SheetRules`; `xlsx_rules::read(src, sheet)`, `xlsx_rules::write(sheet,
  ws)`.
- App hooks: `rules::ribbon` (Conditional Formatting in
  `Slot::HomeStyles`, Data Validation in `Slot::DataTools`);
  `dialogs/rules.rs` (`KEY = "rules"`).

### WP2: filter drop-down, Sort dialog keys, Remove Duplicates

- Files: `aos-core/src/data.rs`, `aos-app/src/filter.rs`,
  `aos-app/src/dialogs/sort.rs`.
- Model: `AutoFilter { range, keep, criteria: BTreeMap<u32, ColumnFilter>,
  sort: Option<SortState> }` (`AutoFilter::new(range)`); `ColumnFilter` and
  `SortState` are yours. Existing filter code: `Book::set_filter`,
  `filter_values`, `apply_filter` in `edit.rs` (ask under Hooks to change
  them; add new helpers as `impl Book` in `data.rs`).
- Core hooks: `data::read_xlsx(src, sheet)`, `data::write_xlsx(sheet, ws)`
  (the filter range itself is already read and written).
- App hooks: `filter::READY` (Ctrl+Shift+L, `Action::ToggleFilter`),
  `filter::Ui`, `ribbon` (`Slot::DataSortFilter`, `Slot::DataTools`),
  `paint_overlay` (the header buttons), `mouse_down`, `context_menu`, `run`
  (toggles the filter today). `dialogs/sort.rs` holds the working one-key
  Sort dialog (`sort::open(s)` is what Data > Sort and Custom Sort call):
  make it multi-key there.

### WP3: charts

- Files: `aos-core/src/chart/` (`mod.rs`, `xlsx.rs`), `aos-app/src/chart/`
  (`mod.rs`), `aos-app/src/dialogs/chart.rs`.
- Model: `Sheet::drawings: Drawings { charts: Vec<Chart> }`, `Chart { anchor:
  Anchor { from: CellRef, to: CellRef } }` (`SheetMeta::drawings`).
- Core hooks: `impl SheetPart for Drawings`; `chart::xlsx::read(src,
  sheet)`, `chart::xlsx::write(sheet, ws)`.
- App hooks: `chart::READY` (Alt+F1, `Action::InsertChart`), `chart::Ui`,
  `ribbon` (`Slot::InsertCharts`), `paint_overlay`, `mouse_down`,
  `context_menu`, `run`; `dialogs/chart.rs` (`KEY = "chart"`).

### WP4: pivot tables

- Files: `aos-core/src/pivot.rs`, `aos-app/src/pivotpane.rs`,
  `aos-app/src/dialogs/pivot.rs`.
- Model: `Sheet::pivots: SheetPivots { tables: Vec<PivotTable { name,
  location: Range }> }` (`SheetMeta::pivots`); `BookParts::pivot_caches:
  Vec<PivotCache>` (`Book::edit_parts`). Write a pivot's output cells with
  `Book::edit_cells` inside the same `apply`.
- Core hooks: `impl SheetPart for SheetPivots`; `pivot::read_xlsx(src,
  sheet)`, `pivot::read_caches(src: &mut BookSource, parts: &mut
  BookParts)`, `pivot::write_xlsx(sheet, ws)`, `pivot::wants_patch(book) ->
  bool`, `pivot::patch_xlsx(book, files)` (rust_xlsxwriter cannot write
  pivots).
- App hooks: `pivotpane::READY` (`Action::InsertPivotTable`, no default
  key), `pivotpane::Ui`, `ribbon` (`Slot::InsertTables`), `pane(ui: &Ui,
  shared: &Shared, cx: &App) -> Option<AnyElement>` (drawn right of the
  grid), `context_menu`, `run`; `dialogs/pivot.rs` (`KEY = "pivot"`).

### WP5: function library breadth

- Files: `aos-core/src/formula/stats.rs`, `text_more.rs`, `array.rs`.
- Each has `pub(crate) const TABLE: &[Entry]`, already registered in
  `functions.rs` (`TABLES`). Add entries sorted by name; no name may be in
  two tables (the test `table_is_sorted_and_complete` checks both).
  `Entry = (name, fn(&mut Ctx, &[Expr]) -> V, min args, max args,
  volatile)`. The helpers `arg`, `num1`, `nums`, `text1`, `is`, `raw_grid`,
  `chars` and `MANY` in `functions.rs` are `pub(crate)` for you.
- Not done by P0: spilling. A dynamic array result filling the cells below
  and right needs changes in `eval.rs`, `calc.rs` and `book.rs`; write them
  under Hooks.

### WP6: tables and structured references

- Files: `aos-core/src/table.rs`, `aos-core/src/formula/structured.rs`,
  `aos-app/src/tables.rs` (added by P0: ribbon, menu, key),
  `aos-app/src/dialogs/table.rs`.
- Model: `Sheet::tables: SheetTables { tables: Vec<Table { name, range }> }`
  (`SheetMeta::tables`).
- Core hooks: `table::decorate(book, sheet, c, out)` (banding, header);
  `impl SheetPart for SheetTables`; `table::read_xlsx`, `table::write_xlsx`.
  Structured references: the lexer calls `structured::scan(after: &str) ->
  Option<usize>` where an identifier is followed by `[` and makes the whole
  `Table1[Col]` one name token; `BookResolver::name` falls back to
  `structured::resolve(name: &str, sheet: usize, sheets: &[Sheet]) ->
  Option<Expr>` when no defined name matches. Bare `[@Col]` (no table name)
  is not routed yet: ask under Hooks for a lexer branch on `[`.
- App hooks: `tables::READY` (Ctrl+T, `Action::InsertTable`), `ribbon`
  (`Slot::InsertTables`, `Slot::HomeStyles`), `context_menu`, `run`;
  `dialogs/table.rs` (`KEY = "table"`).

### WP7: comments, notes and hyperlinks

- Files: `aos-core/src/notes.rs`, `aos-app/src/notes.rs`,
  `aos-app/src/dialogs/notes.rs`.
- Model: `Sheet::notes: SheetNotes { notes: BTreeMap<CellRef, Note { author,
  text }>, threads: BTreeMap<CellRef, Thread>, links: BTreeMap<CellRef,
  Hyperlink { target }> }` (`SheetMeta::notes`).
- Core hooks: `notes::decorate` (set `out.corner`; a link can set `color`
  and `underline`); `impl SheetPart for SheetNotes`; `notes::read_xlsx`,
  `notes::write_xlsx`.
- App hooks: `notes::READY` (Shift+F2 `Action::NewNote`, Ctrl+K
  `Action::InsertLink`), `notes::Ui`, `ribbon` (`Slot::InsertLinks`,
  `Slot::InsertComments`, `Slot::ReviewComments`, `Slot::ReviewNotes`),
  `hover(shared, frame, x, y, cx: &mut App) -> bool` (true redraws),
  `elements(ui, s, frame, c: &Colours) -> Vec<AnyElement>` (the card,
  absolutely positioned in the grid), `context_menu`, `run`;
  `dialogs/notes.rs` (`KEY = "notes"`).
- Not done by P0: cut and paste, sort and fill moving notes with their
  cells; write them under Hooks (`edit.rs`).

### WP8: page layout

- Files: `aos-core/src/print.rs` (all of it), `aos-app/src/pagelayout.rs`,
  `aos-app/src/dialogs/pagesetup.rs`.
- Model: `Sheet::print: SheetPrint { title_rows, title_cols: Option<(u32,
  u32)>, row_breaks, col_breaks: Vec<u32>, header, footer: String }`
  (`SheetMeta::print`). `PrintSetup` (paper, margins) is still chosen on
  the Print page and not kept on the sheet; moving it is yours.
- Core hooks: `impl SheetPart for SheetPrint`; `print::read_xlsx`,
  `print::write_xlsx` (print titles are `_xlnm.Print_Titles` names, which
  `xlsx_read` skips: read them from `src.part("xl/workbook.xml")`).
- App hooks: `pagelayout::READY` (shows the Page Layout tab),
  `pagelayout::Ui`, `ribbon` (`Slot::PageSetup`, `Slot::PageScale`,
  `Slot::PageSheetOptions`, `Slot::InsertText`, `Slot::ViewWorkbook`),
  `paint_overlay` (page breaks, drawn first); `dialogs/pagesetup.rs`
  (`KEY = "pagesetup"`).

### WP9: protection and Review

- Files: `aos-core/src/protect.rs`, `aos-app/src/review.rs`,
  `aos-app/src/dialogs/protect.rs`.
- Model: `Sheet::protection: Option<SheetProtection>`
  (`SheetMeta::protection`); `BookParts::protection:
  Option<WorkbookProtection>` (`Book::edit_parts`).
- Core hooks: `protect::check_edit(book, sheet, c) -> Result<(), String>`,
  called for every typed entry; `protect::read_xlsx`,
  `protect::read_workbook(src, parts)`, `protect::write_xlsx`,
  `protect::wants_patch`, `protect::patch_xlsx`.
- App hooks: `review::READY` (shows the Review tab, F7
  `Action::Spelling`), `ribbon` (`Slot::ReviewProofing`,
  `Slot::ReviewProtect`), `context_menu` (Protect Sheet on a tab), `run`;
  `dialogs/protect.rs` (`KEY = "protect"`).
- Not done by P0: refusing the other edits on a protected sheet (format,
  clear, insert, delete, sort, paste). `check_edit` is only called for
  typing; write the rest under Hooks.

### WP10: formula authoring aids

- Files: `aos-app/src/autocomplete.rs`, `aos-app/src/audit.rs`,
  `aos-app/src/dialogs/names.rs`.
- No model fields: trace arrows and evaluation steps are `audit::Ui`.
  Defined names already exist (`Book::names`, `define_name`); deleting and
  editing need `impl Book` in core: ask under Hooks, or use `apply` with
  existing edits.
- App hooks: `autocomplete::Ui`, `autocomplete::changed(shared, text: &str,
  window, cx)` (every keystroke in the cell or the bar),
  `autocomplete::elements(ui, s, frame, c) -> Vec<AnyElement>`;
  `audit::READY` (Ctrl+F3 `Action::NameManager`), `audit::Ui`, `ribbon`
  (`Slot::FormulasNames`, `Slot::FormulasAuditing`), `paint_overlay`
  (arrows), `context_menu`, `run`; `dialogs/names.rs` (`KEY = "names"`).
- Not done by P0: Tab and arrows choosing a suggestion while typing; they
  reach `editing.rs` first. Write the interception under Hooks.

### WP11: file fidelity

- Files: `aos-core/src/io/xlsx_read.rs`, `io/xlsx_write.rs`, `io/ods.rs`,
  `aos-core/src/io/keep.rs`, `aos-core/src/rich.rs`.
- Model: `Cell::rich: Option<Box<RichText { runs: Vec<Run { text }> }>>`;
  `Book::kept: KeptParts { parts: Vec<(String, Vec<u8>)> }` (`Book::kept()`),
  `Sheet::kept: SheetKept { elements: Vec<String> }`. Not under undo.
- Hooks: `keep::read_sheet(src, sheet)`, `keep::read_book(src, book)`,
  `keep::wants_patch`, `keep::patch_xlsx`, and `keep::dropped_features(book)
  -> Vec<String>` (also `aos_core::io::dropped_features`), whose lines the
  Info page shows as warnings.
- The reader and writer now call `parts::read_sheet`, `parts::read_book`,
  `parts::write_sheet` and `parts::finish`: keep those calls where they are.
  Each hook reparses the worksheet XML it needs; if that is slow on big
  files, collecting the non-cell elements once in `read_sheet` is yours to
  offer.
- Not done by P0: painting rich text in the grid (`grid.rs`); write it under
  Hooks.

### WP12: Paste Special, Format Painter and clipboard

- Files: `aos-app/src/clipboard.rs`, `aos-core/src/paste.rs`,
  `aos-app/src/dialogs/paste.rs`.
- `copy` and `paste` moved from `workspace.rs` to `clipboard.rs` unchanged
  (with their tests); `run_action` calls them there.
- Model: `paste::PasteSpecial { values, formulas, formats, skip_blanks,
  transpose }`. Add the paste itself as `impl Book` in `paste.rs`.
- App hooks: `clipboard::READY` (Ctrl+Alt+V `Action::PasteSpecial`),
  `clipboard::Ui` (Format Painter), `ribbon` (`Slot::HomeClipboard`),
  `paste_rows(rows, cx)` (under Paste in every grid menu), `paint_overlay`,
  `mouse_up(shared, window, cx)` (after every press on the grid), `run`;
  `dialogs/paste.rs` (`KEY = "paste"`).
