<div align="center">
    <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="assets/logo-light.png">
        <img alt="Alterion Logo" src="assets/logo-dark.png" width="400">
    </picture>
</div>

<div align="center">

# Alterion Open Sheets

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-orange?style=flat&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![GPUI](https://img.shields.io/badge/UI-GPUI-blueviolet?style=flat)](https://www.gpui.rs/)
[![Release](https://img.shields.io/github/v/release/Alterion-Software/Alterion-Open-Sheets?include_prereleases&sort=semver&label=release)](https://github.com/Alterion-Software/Alterion-Open-Sheets/releases/latest)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20macOS-lightgrey)](#download)
[![Status](https://img.shields.io/badge/status-0.1.0--alpha-cyan)](#not-implemented)

_A free spreadsheet. A real formula engine behind an Excel style ribbon, reading and writing Excel's own files._

</div>

---

## What it does

A desktop spreadsheet: a grid, a formula engine with a dependency graph and
391 worksheet functions, dynamic arrays, tables with structured references,
pivot tables, charts, conditional formatting, data validation, sorting and
filtering, outlines and subtotals, Goal Seek, formula auditing, and sheet and
workbook protection, drawn behind a ribbon that follows Microsoft Excel's
layout.

Open Sheets has no file format of its own. Workbooks are saved as `.xlsx`, so
a file made here opens in Excel and a file made in Excel opens here. What an
`.xlsx` holds that this application does not model is kept and written back.

There is no account needed, no server and no webview.

```
cargo run -p aos-app        # launch
cargo test --workspace      # formulas, calculation order, file round trips, a million rows
```

## Layout

```
crates/aos-core     the workbook, the formula engine and the files, no UI
  book.rs           the workbook: the facade the application edits everything through
  sheet.rs          a worksheet: sparse cells, row and column geometry, merges
  addr.rs           cell addresses and ranges, in A1 notation and as numbers
  value.rs input.rs what a cell holds, and what typing into one means
  calc.rs           the dependency graph: which formulas read which cells,
                    and the order to recalculate them in
  formula/          lexer -> parser -> evaluation, the functions, dynamic
                    arrays, criteria, structured references, and rewriting
                    references when the sheet changes shape
  numfmt.rs date.rs Excel number formats and date serial numbers
  style.rs rich.rs  cell formatting, and rich text runs inside one cell
  rules.rs decor.rs conditional formatting and data validation
  table.rs          Excel tables: name, range, header and totals rows
  pivot.rs          pivot tables
  chart/            charts: data, Excel's automatic axis scaling, layout as shapes
  data.rs           AutoFilter criteria, multi-key sort
  outline.rs        grouping rows and columns into levels
  whatif.rs         Goal Seek
  paste.rs          Paste Special
  notes.rs          notes, threaded comments and hyperlinks
  protect.rs        sheet and workbook protection, password protected .xlsx
  print.rs          page setup, cutting a sheet into pages, PDF
  structure.rs      rows, columns, sizes, merges, panes
  templates.rs      the starting points on the welcome screen
  io/               .xlsx read and write, .xls and .ods, delimited text,
                    and keeping what is not modelled

crates/aos-app      the spreadsheet on top of the shared app shell
  identity.rs       who the application is, as the shell needs to know
  ribbon.rs         the ribbon tabs and the Quick Access Toolbar
  backstage.rs      File menu: start page, templates, file browser, print, export
  grid.rs           the worksheet: headings, cells, the selection, the mouse
  editing.rs        typing into a cell, and pointing at cells while typing
  formulabar.rs     the name box, the function button and the formula text
  autocomplete/     function autocomplete and argument tips
  audit/            Trace Precedents and Dependents, Error Checking, Evaluate Formula
  chart/            charts drawn over the cells, selected, moved and resized
  filter.rs         the AutoFilter drop-downs
  tables.rs         Insert Table, Format as Table, the table tools
  pivotpane.rs      PivotTable and its fields
  rules.rs          conditional formatting and data validation
  outline.rs        Group, Ungroup, Subtotal
  pagelayout.rs     the Page Layout tab, headers and footers, page breaks
  review.rs         Spelling, Workbook Statistics, protection
  notes.rs          notes, comments and hyperlinks on the grid
  clipboard.rs      Copy, Cut and Paste, to and from other applications
  sheettabs.rs      the sheet tabs: pick, add, rename, delete, reorder
  dialogs/          Format Cells, Sort, Paste Special, Name Manager, Page Setup,
                    Goal Seek, Go To Special, charts, pivots, rules, protection
  contextmenu.rs    right-click menus
  keymap.rs         the rebindable commands
  recovery.rs       snapshots of unsaved work
  settings.rs       the spreadsheet's own sections of the preferences file

crates/aos-launcher the splash the menu entry starts

../alterion-open-app-shell   the shell every Alterion application shares:
                    window chrome, theme, controls, the ribbon and File menu
                    frames, the account, updates, recovery, settings, the
                    launcher and the print spooler. Beside this repository.
```

## The formula engine

A formula is lexed into tokens, parsed into an expression tree with Excel's
operator precedence, and evaluated against the workbook with Excel's rules for
coercion and errors. The dependency graph records which formulas read which
cells, so an edit recalculates what depends on it, in order, and nothing else.

Supported: 391 functions across maths, statistics, text, date, lookup,
logical, financial and engineering; dynamic arrays that spill (`SEQUENCE`,
`FILTER`, `SORT`, `SORTBY`, `UNIQUE`); the criteria language of `SUMIF` and
`COUNTIFS`; structured references into tables (`Table1[Amount]`, `[@Amount]`);
and defined names. References in formula text are rewritten when rows and
columns are inserted, deleted or moved.

`LET`, `LAMBDA`, `CELL` and `INFO` are not there yet.

## File formats

| Format | Open | Save |
| --- | --- | --- |
| `.xlsx` | yes, password protected ones too | yes, the main format |
| `.xls` | yes, values and formulas | no |
| `.ods` | yes | yes |
| `.csv` | yes | yes |
| `.tsv` | yes | yes |
| PDF | | export |

Delimited text is typed field by field the way Excel does when it opens one.
OpenDocument formulas are converted between OpenFormula and Excel's syntax.

## Download

Every release on the [releases page](https://github.com/Alterion-Software/Alterion-Open-Sheets/releases/latest)
carries a build for each platform, with a `SHA256SUMS` file to check them
against:

| Platform | File |
| --- | --- |
| Linux, any distribution | `alterion-open-sheets-<version>-x86_64-linux.tar.gz`, or the `.AppImage` |
| Debian, Ubuntu | `alterion-open-sheets-<version>-x86_64-linux.deb` |
| Fedora, openSUSE | `alterion-open-sheets-<version>-x86_64-linux.rpm` |
| Older Linux (glibc 2.35, Ubuntu 22.04) | the same files, named `...-x86_64-linux-compat.*` |
| Windows x64 | `AlterionOpenSheets-<version>-setup.exe` |
| macOS, Apple silicon and Intel | `AlterionOpenSheets-<version>.dmg` |

The macOS disk image is not notarised yet, so the first launch needs a right
click on the app and Open, once.

## Building

Open Sheets builds against one sibling repository, checked out next to it:

```
alterion-open-sheets/         this repository
alterion-open-app-shell/      the shared desktop shell and its patched gpui
                              https://github.com/Alterion-Software/alterion-open-app-shell
```

Then `cargo build --release -p aos-app -p aos-launcher`. Stable Rust is enough.

On Linux gpui also needs the X11, Wayland, xkbcommon and fontconfig
development libraries:

```
# Arch
sudo pacman -S libxcb libxkbcommon libxkbcommon-x11 wayland fontconfig
# Debian, Ubuntu
sudo apt install libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev
# Fedora
sudo dnf install libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel fontconfig-devel
```

The build produces two binaries: `alterion-open-sheets`, the application, and
`alterion-sheets-launcher`, the splash that checks for an update and then
starts it.

## Packaging

`packaging/` holds every route.

```
./install.sh                             # Linux, current user, under ~/.local
./install.sh --system                    # Linux, everyone (needs sudo)
./install.sh --build                     # build from source instead of downloading
./install.sh --uninstall                 # remove it again
cd packaging/aur && makepkg -si          # Arch, so pacman owns the files
packaging/windows/build-installer.sh     # Windows setup.exe, cross-built from Linux
packaging/macos/build-dmg.sh             # macOS universal .app and .dmg
```

Installing lists Open Sheets under "Open with" for `.xlsx`, `.xls`, `.ods`,
`.csv` and `.tsv`, but never makes it the default. To choose it, use "Open
with" in your file manager and make it the default there, or on Linux for
example:

```
xdg-mime default alterion-open-sheets.desktop application/vnd.openxmlformats-officedocument.spreadsheetml.sheet
```

See [packaging/README.md](packaging/README.md) for the Windows installer and
the macOS disk image.

## Not implemented

Honest list, kept current. Feature by feature status is in
[docs/FEATURES.md](docs/FEATURES.md).

**Release files are not signed yet.** The checksums are published, but there
is no signature beside them, and the macOS disk image is not notarised.

**Pictures, shapes and sparklines** in a file are kept on a round trip, but
they are not shown.

**Rotated text** is absent: gpui draws none, and the angle is not kept either.

**Sharing** is absent: no co-authoring, no version history and no Track
Changes.

**Data tools** stop short of Flash Fill, Advanced Filter, Scenario Manager,
Data Table, Consolidate, Forecast and Power Query.

**Views** have no Page Layout view, and no Split, New Window or Arrange.

**Themes and Cell Styles** are absent. Theme colours in a file are resolved
when it is read.

## Settings and recovery

Settings are kept in `~/.config/alterion-open-sheets/` on Linux, and under
`HKCU\Software\Alterion\Open Sheets` on Windows, in a file a person can read
and edit.

Unsaved work is snapshotted while there are changes. A session that ends
without saving, including a crash or a kill, is offered back on the next start.

## Support

Bugs and feature requests belong in the
[issue tracker](https://github.com/Alterion-Software/Alterion-Open-Sheets/issues),
where somebody else with the same problem can find them.

## License

[Apache-2.0](LICENSE).

---

<div align="center">

In partnership with CoralDune Partners

<br>

<picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/coraldune-mono-white.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/coraldune-mono-black.png">
    <img alt="CoralDune" src="assets/coraldune-mono-black.png" height="48">
</picture>
&nbsp;&nbsp;&nbsp;&nbsp;
<picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/dunespan-mono-white.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/dunespan-mono-black.png">
    <img alt="DuneSpan" src="assets/dunespan-mono-black.png" height="36">
</picture>

</div>
