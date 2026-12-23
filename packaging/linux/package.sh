#!/usr/bin/env bash
# Build Alterion Open Sheets for Linux x86_64 and package it:
#
#   <out>/alterion-open-sheets-<version>-x86_64-linux.tar.gz    always
#   <out>/alterion-open-sheets-<version>-x86_64-linux.deb       needs nfpm
#   <out>/alterion-open-sheets-<version>-x86_64-linux.rpm       needs nfpm
#   <out>/alterion-open-sheets-<version>-x86_64-linux.AppImage  needs appimagetool
#
#   packaging/linux/package.sh [--out DIR] [--formats "tar deb rpm appimage"]
#
# <out> is target/release-artifacts unless --out says otherwise, the same
# directory packaging/release.sh publishes from. A format whose tool is missing
# is skipped with a note, so a plain dev box still gets the tarball.
#
# The tarball is the one the in-app updater and install.sh fetch, so its name
# and its flat layout (the two binaries and the desktop files at the top
# level) are a contract with already installed copies: do not change either.
#
# With RPM_SIGNING_KEY set (a file holding the release key's private half) the
# .rpm is signed; nfpm reads the passphrase from NFPM_RPM_PASSPHRASE.
# With APPIMAGETOOL_URL set, appimagetool is downloaded when it is missing.
#
# The binaries need the glibc of the machine that built them, or newer. With
# LINUX_FLAVOUR set (CI: "compat", built on Ubuntu 22.04, glibc 2.35) every
# file is named ...-x86_64-linux-<flavour>.*, which the updater's
# "-x86_64-linux.tar.gz" match deliberately does not pick up.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
# The shared app shell the application is built on, which also holds the
# patched copies of gpui the workspace builds against. It sits beside this
# repository, as Cargo.toml expects.
shell="${ALTERION_SHELL_DIR:-$root/../alterion-open-app-shell}"
out="$root/target/release-artifacts"
formats="tar deb rpm appimage"

while [ $# -gt 0 ]; do
  case "$1" in
    --out)     out="$2"; shift 2 ;;
    --formats) formats="$2"; shift 2 ;;
    -h|--help) sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)         echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
note() { printf '  note: %s\n' "$1"; }
die()  { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }
has()  { case " $formats " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

[ "$(uname -m)" = x86_64 ] || die "only x86_64 is packaged; the updater and install.sh know no other Linux build"
[ -f "$shell/Cargo.toml" ] || die "alterion-open-app-shell not found at $shell (set ALTERION_SHELL_DIR)"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || die "could not read version from Cargo.toml"
name=alterion-open-sheets
launcher=alterion-sheets-launcher
docicon=alterion-sheets-document
basename="$name-$version-x86_64-linux${LINUX_FLAVOUR:+-$LINUX_FLAVOUR}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="$root/target/linux-package"
stage="$work/root"

step "Building $name $version${LINUX_FLAVOUR:+ ($LINUX_FLAVOUR)}"
# The application and the launcher the menu entry starts, both from the one
# workspace, so the splash always matches the application it starts.
cargo build --release -p aos-app -p aos-launcher --manifest-path "$root/Cargo.toml"

step "Staging"
# One tree every format is cut from, laid out the way the AUR package installs
# it. The two binaries share a directory because the launcher looks for the
# application beside itself.
rm -rf "$work"
install -Dm755 "$root/target/release/$name"     "$stage/usr/bin/$name"
install -Dm755 "$root/target/release/$launcher" "$stage/usr/bin/$launcher"
strip "$stage/usr/bin/"* 2>/dev/null || true
install -Dm644 "$here/$name.desktop" "$stage/usr/share/applications/$name.desktop"
install -Dm644 "$here/$name.svg"     "$stage/usr/share/icons/hicolor/scalable/apps/$name.svg"
install -Dm644 "$here/$name.xml"     "$stage/usr/share/mime/packages/$name.xml"
# The document artwork goes in under its own name, not under a MIME type's
# name, exactly as install.sh and the AUR package place it: installing it as
# `text-csv.svg` and the like would swap the icon every spreadsheet on the
# machine wears.
install -Dm644 "$here/$docicon.svg" \
  "$stage/usr/share/icons/hicolor/scalable/mimetypes/$docicon.svg"
install -Dm644 "$root/LICENSE" "$stage/usr/share/licenses/$name/LICENSE"
if [ -f "$root/README.md" ]; then
  install -Dm644 "$root/README.md" "$stage/usr/share/doc/$name/README.md"
fi
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$stage/usr/share/applications/$name.desktop"
fi

if has tar; then
  step "Tarball"
  # Flat, exactly as install.sh and the updater unpack it.
  rm -f "$out/$basename.tar.gz"
  tar -czf "$out/$basename.tar.gz" \
      -C "$stage/usr/bin" "$name" "$launcher" \
      -C "$here" "$name.desktop" "$name.svg" "$name.xml" "$docicon.svg"
  echo "  $out/$basename.tar.gz"
fi

for fmt in deb rpm; do
  has "$fmt" || continue
  step ".$fmt"
  if ! command -v nfpm >/dev/null; then
    note "nfpm not found, skipping .$fmt"
    continue
  fi
  sed "s|\${STAGE}|$stage|g" "$here/nfpm.yaml" > "$work/nfpm.yaml"
  if [ "$fmt" = rpm ] && [ -n "${RPM_SIGNING_KEY:-}" ]; then
    printf 'rpm:\n  signature:\n    key_file: %s\n' "$RPM_SIGNING_KEY" >> "$work/nfpm.yaml"
    echo "  signing the .rpm with the release key"
  fi
  rm -f "$out/$basename.$fmt"
  VERSION="$version" NFPM_ARCH=amd64 \
    nfpm package -f "$work/nfpm.yaml" -p "$fmt" -t "$out/$basename.$fmt"
  echo "  $out/$basename.$fmt"
done

if has appimage; then
  step "AppImage"
  tool="$(command -v appimagetool || true)"
  if [ -z "$tool" ] && [ -n "${APPIMAGETOOL_URL:-}" ]; then
    tool="$root/target/appimagetool"
    [ -x "$tool" ] || { curl -fsSL -o "$tool" "$APPIMAGETOOL_URL" && chmod +x "$tool"; }
  fi
  if [ -z "$tool" ]; then
    note "appimagetool not found (set APPIMAGETOOL_URL to fetch it), skipping .AppImage"
  else
    appdir="$work/AlterionOpenSheets.AppDir"
    mkdir -p "$appdir"
    cp -R "$stage/usr" "$appdir/usr"
    cp "$here/$name.desktop" "$appdir/$name.desktop"
    cp "$here/$name.svg" "$appdir/$name.svg"
    cat > "$appdir/AppRun" <<'RUN'
#!/bin/sh
# The launcher, as the menu entry does: it starts the application beside itself.
here="$(dirname "$(readlink -f "$0")")"
exec "$here/usr/bin/alterion-sheets-launcher" "$@"
RUN
    chmod +x "$appdir/AppRun"
    rm -f "$out/$basename.AppImage"
    ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$appdir" "$out/$basename.AppImage"
    echo "  $out/$basename.AppImage"
  fi
fi
