# Changelog

Notable changes, newest first. Dates are the day a version was tagged.

## 0.1.0-alpha

2026-12-23. The first of Alterion Open Sheets. Nothing here has been released
before, so this section is what exists rather than what changed.

**A spreadsheet that works with Excel's files.** Workbooks open from and save
to `.xlsx`, the main format. `.xls`, `.ods`, `.csv` and `.tsv` open; `.ods`,
`.csv` and `.tsv` also save; a sheet exports to PDF.

**A grid and a formula engine.** A workbook of sheets to edit, and formulas
that are calculated from the cells they refer to. How much of Excel is covered,
and what is not there yet, is tracked feature by feature in
`docs/EXCEL-PARITY.md`.

**Stable Rust.** The gpui the window is drawn with is vendored with the two
nightly-only calls it made swapped for stable ones, so `cargo build --release`
works on a stable toolchain.

**Packaging.** A user install to `~/.local` on Linux (`install.sh`, with
`--build` and `--uninstall`), an AUR package, an NSIS installer for Windows and
a universal disk image for macOS. A splash launcher checks for an update before
the application starts. Every route lists the application for `.xlsx`, `.xls`,
`.ods`, `.csv` and `.tsv` without making it the default for any of them.
