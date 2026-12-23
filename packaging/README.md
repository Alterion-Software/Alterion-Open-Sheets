# Packaging

Every route installs the same two binaries: `alterion-open-sheets`, the
application, and `alterion-sheets-launcher`, the splash that checks for an
update and then starts it. There is no webview and no server, so nothing else
has to be bundled or installed beside them.

None of the routes makes Alterion Open Sheets the default for any file type.
Each lists it for `.xlsx`, `.xls`, `.ods`, `.csv` and `.tsv`, so it appears
under "Open with", and leaves the choice of default to the person.

Both binaries build against `alterion-open-app-shell`, which has to be checked
out beside this repository (`../alterion-open-app-shell`): the application and
the launcher are built on it, and it holds the patched copies of gpui the
workspace's `[patch.crates-io]` points at. Every script here looks for it
there, or at `ALTERION_SHELL_DIR`.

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

### Packages

```
packaging/linux/package.sh
```

builds the two binaries and writes, into `target/release-artifacts`:

- `alterion-open-sheets-<version>-x86_64-linux.tar.gz`, the flat tarball
  `install.sh` and the in-app updater download. Its name and layout are what
  installed copies ask for, so neither may change.
- `.deb` and `.rpm` with the same base name, when `nfpm` is installed
  (described by `linux/nfpm.yaml`).
- `.AppImage`, when `appimagetool` is installed, or `APPIMAGETOOL_URL` says
  where to fetch it.

A format whose tool is missing is skipped with a note. `--out DIR` writes
somewhere else, and `--formats "tar deb"` picks formats. With
`LINUX_FLAVOUR=compat` every file is named `...-x86_64-linux-compat.*`, which
is how the release workflow labels the build made on an older Ubuntu.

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

gpui's Direct3D renderer compiles its shaders with `fxc.exe` in a release
build, and `fxc` only runs on Windows. Where there is none, set
`GPUI_SHADERS_DIR` to a directory holding the `.cso` files a Windows build
produced; the release workflow does this with its `windows-shaders` job.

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

The release workflow does this on GitHub when these secrets are set in the
`release-signing` environment (Settings, Environments, release-signing,
Environment secrets):

| Secret | What it holds |
|---|---|
| `MACOS_CERTIFICATE_P12` | The Developer ID Application certificate and its private key, exported from Keychain Access as a `.p12`, then base64 encoded |
| `MACOS_CERTIFICATE_PASSWORD` | The password chosen when exporting the `.p12` |
| `APPLE_API_KEY_P8`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` | An App Store Connect API key: the `.p8` file's text, its key ID and the issuer ID |
| or `APPLE_ID`, `APPLE_APP_PASSWORD`, `APPLE_TEAM_ID` | An Apple ID, an app-specific password and the team ID |

Without the certificate the image is signed ad hoc. With the certificate but
neither notarisation set, it is signed but Gatekeeper still warns.

## Releases

### On GitHub Actions

Pushing a `v<version>` tag builds everything on GitHub Actions
(`.github/workflows/release.yml`):

| Job | Runs on | Produces |
|---|---|---|
| Linux | `ubuntu-latest` | `.tar.gz`, `.deb`, `.rpm`, `.AppImage` |
| Linux compat | `ubuntu-22.04` | the same, named `...-x86_64-linux-compat.*` |
| Windows shaders | `windows-latest` | gpui's compiled Direct3D shaders, an input to the Windows job |
| Windows | `ubuntu-latest`, cross-built | `AlterionOpenSheets-<version>-setup.exe` |
| macOS | `macos-latest` | `AlterionOpenSheets-<version>.dmg` (universal) |
| Release | `ubuntu-latest` | `SHA256SUMS`, `SHA256SUMS.asc` when the release key is set, `latest`, and a draft release holding all of it |

The tag must be `v` followed by the version in `Cargo.toml`, and
`CHANGELOG.md` must have a `## <version>` section, which becomes the release
notes; either mistake stops the run before anything is built. If the macOS
job fails for want of a runner, the draft goes out without the `.dmg`, with a
warning; rerunning the failed jobs adds it and rewrites the checksums.

Nothing is public until the draft is opened on GitHub and published, as the
latest release and not as a prerelease: the updater's GitHub fallback reads
`/releases/latest/`, which skips prereleases.

`install.sh` and the updater ask GitLab first, so a release that exists only
on GitHub reaches neither. Once the draft is published, copy its files into
the GitLab package with the script below:

```
rm -rf target/release-artifacts
gh release download v<version> --dir target/release-artifacts
( cd target/release-artifacts && sha256sum -c --strict SHA256SUMS )
GITLAB_TOKEN=... GITLAB_PROJECT_ID=... packaging/release.sh --publish
```

Leave `GITHUB_REPO` unset for that last command: the GitHub release already
exists, and `--publish` would try to create it a second time.

What the repository needs, under Settings > Secrets and variables > Actions:

- **Variable** `ALTERION_SHELL_REPO`: the git URL of the app shell, which the
  workspace builds against from beside this checkout. Optionally
  `ALTERION_SHELL_REF` to pin a branch or tag.
- **Secret** `SIBLINGS_TOKEN`: a read token for the shell, only if it is
  private.
- **Environment** `release-signing`, optionally holding the secrets
  `RELEASE_GPG_KEY` (the release key's private half, ASCII armoured) and
  `RELEASE_GPG_PASSPHRASE`. Its public half has to be committed as
  `linux/alterion-open-sheets-signing-key.asc`; the run checks the secret
  against it. Without the secrets the `.rpm` and `SHA256SUMS` go out unsigned,
  with a warning. GitHub creates the environment on the first run if it does
  not exist.

### From this machine

```
GITLAB_TOKEN=... GITLAB_PROJECT_ID=... packaging/release.sh --all
```

Builds the Linux packages (with `linux/package.sh`) and the Windows installer,
tags the release, uploads everything to the GitLab generic package
`alterion-open-sheets` under the version and creates the GitLab release from
the matching `CHANGELOG.md` section. `latest` and `SHA256SUMS` also go to the fixed `latest` slot, which is
the one address a running application checks for updates. The tag push starts
the workflow above as well; if this route has already published the GitHub
release, the workflow uploads nothing and says so.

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
