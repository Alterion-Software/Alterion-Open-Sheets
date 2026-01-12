# Packaging

Every route installs the same two binaries: `alterion-open-sheets`, the
application, and `alterion-sheets-launcher`, the splash that checks for an
update and then starts it. There is no webview and no server, so nothing else
has to be bundled or installed beside them.

None of the routes makes Alterion Open Sheets the default for any file type.
Each lists it for `.xlsx`, `.xls`, `.ods`, `.csv` and `.tsv`, so it appears
under "Open with", and leaves the choice of default to the person.

## Linux

From a checkout, for the current user, under `~/.local`:

```
./install.sh            # download the release build
./install.sh --build    # or build it from source
./install.sh --uninstall
```

`--system` installs under `/usr/local` for everyone instead.

On Arch, the AUR package builds from source and lets `pacman` own the files.
See `aur/README.md`.

```
cd packaging/aur && makepkg -si
```

## Windows, via an installer

An NSIS installer that cross-builds from Linux, so releases can be cut from the
same machine.

```
packaging/windows/build-installer.sh
```

It produces `packaging/windows/dist/AlterionOpenSheets-<version>-setup.exe`,
which installs both binaries, adds Start menu and desktop shortcuts (they start
the launcher), offers the application under "Open with" for the five
spreadsheet types, and writes an Add or Remove Programs entry with a working
uninstaller. Settings live under `HKCU\Software\Alterion\Open Sheets` (or HKLM
for an install for everyone); every ProgID is `AlterionOpenSheets.<ext>`.

The machine being installed onto needs nothing installed by hand, and in
particular not Rust. A binary built against the GNU toolchain can want a few
MinGW runtime libraries beside it; the build script reads the actual list out
of the compiled binaries with `objdump` and copies only those.

Prerequisites on Arch:

```
pacman -S nsis mingw-w64-gcc imagemagick
rustup target add x86_64-pc-windows-gnu
```

The `.ico` files are generated from the SVGs in `linux/`.

## macOS

```
packaging/macos/build-dmg.sh
```

It produces `packaging/macos/dist/AlterionOpenSheets-<version>.dmg`, holding a
universal `Alterion Open Sheets.app` (Apple silicon and Intel in one binary,
joined with `lipo`) beside a link to Applications, so installing is a drag. The
bundle lists the five spreadsheet types in its `Info.plist` with
`LSHandlerRank` Alternate, so it appears under "Open With" without taking the
default.

**This has to run on a Mac.** Apple's SDK may not be redistributed, so there is
no cross-compiling to it from Linux. Everything the script uses beyond Rust
(`hdiutil`, `iconutil`, `sips`, `lipo`, `codesign`) ships with macOS and the
Xcode command line tools:

```
xcode-select --install
```

### Signing

Optional and off by default. An unsigned image still opens, but the first
launch on any other Mac is refused by Gatekeeper; right clicking the
application and choosing Open gets past it, once per machine. With an Apple
Developer account:

```
SIGN_ID="Developer ID Application: Your Name (TEAMID)" \
NOTARY_PROFILE=alterion \
  packaging/macos/build-dmg.sh
```

## Releasing

```
GITLAB_TOKEN=... GITLAB_PROJECT_ID=... packaging/release.sh --all
```

Builds the Linux tarball and the Windows installer, tags the release, uploads
everything to the GitLab generic package `alterion-open-sheets` under the
version and creates the GitLab release from the matching `CHANGELOG.md`
section. `latest` and `SHA256SUMS` also go to the fixed `latest` slot, which is
the one address a running application checks for updates.

`GITLAB_PROJECT_ID` is the numeric id of
`alterion-software/alterion-open-sheets`. It is not written into the script
because it is not known yet; the script stops with an explanation when it is
missing. Set `GITHUB_REPO=owner/name` as well to mirror the release to GitHub.

The `.dmg` is built on a Mac afterwards and uploaded to the same package and
version, then:

```
GITLAB_TOKEN=... GITLAB_PROJECT_ID=... packaging/release.sh --manifest
```

rehashes what is actually in the package and republishes `SHA256SUMS` and
`latest`.

## Shared assets

`linux/` holds the desktop entry, the application icon, the spreadsheet
document artwork and a MIME file that only adds globs for the five standard
types. The document artwork is installed under its own name, never under a
MIME type's name, so a spreadsheet in a folder keeps the icon its theme gives
it. The Windows and macOS icons are generated from the same SVGs.
