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
[![gpui](https://img.shields.io/badge/gpui-0.3-blueviolet?style=flat)](https://www.gpui.rs/)
[![Status](https://img.shields.io/badge/status-0.1.0--alpha-cyan)](#status)

_A free spreadsheet, and an Excel alternative that reads and writes Excel's own files._

</div>

---

## What it is

A desktop spreadsheet written in Rust and drawn with gpui. Workbooks are saved
as `.xlsx`, so a file made here opens in Excel and a file made in Excel opens
here. There is no account, no server and no webview.

## Status

**0.1.0-alpha**, the first working version. It opens, edits, calculates and
saves workbooks, but a great deal of Excel is not there yet. What works, what
is partial and what is missing is tracked feature by feature in
[docs/EXCEL-PARITY.md](docs/EXCEL-PARITY.md).

## File formats

| Format | Open | Save |
| --- | --- | --- |
| `.xlsx` | yes | yes, the main format |
| `.xls` | yes | no |
| `.ods` | yes | yes |
| `.csv` | yes | yes |
| `.tsv` | yes | yes |
| PDF | | export |

## Building

```
cargo build --release
cargo test --workspace
```

Stable Rust is enough. gpui 0.3 needs a couple of nightly-only library
functions; the patched copies in `vendor/` replace them, and `Cargo.toml`
points at them.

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

## Install

Linux, for the current user under `~/.local`:

```
./install.sh            # download the release build
./install.sh --build    # or build from source
./install.sh --uninstall
```

On Arch, `cd packaging/aur && makepkg -si`. The Windows installer and the macOS
disk image are described in [packaging/README.md](packaging/README.md).

Installing lists Alterion Open Sheets under "Open with" for `.xlsx`, `.xls`,
`.ods`, `.csv` and `.tsv`, but never makes it the default. To choose it, use
"Open with" in your file manager and make it the default there, or on Linux
for example:

```
xdg-mime default alterion-open-sheets.desktop application/vnd.openxmlformats-officedocument.spreadsheetml.sheet
```

Settings are kept in `~/.config/alterion-open-sheets/` on Linux, and under
`HKCU\Software\Alterion\Open Sheets` on Windows.

## License

[Apache-2.0](LICENSE).

Developed by Chace Berry.
