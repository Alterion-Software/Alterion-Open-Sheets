#!/usr/bin/env bash
# Cross-build the Windows binaries and wrap them in an NSIS installer.
#
# Run from anywhere; paths are resolved from the script's own location.
#
#   packaging/windows/build-installer.sh
#
# Needs: rustup target add x86_64-pc-windows-gnu
#        mingw-w64-gcc  (Arch: pacman -S mingw-w64-gcc)
#        nsis           (Arch: pacman -S nsis)
#        imagemagick, to turn the SVG icons into .ico files

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
# The shared app shell the application is built on, which also holds the
# patched copies of gpui the workspace builds against. It sits beside this
# repository, as Cargo.toml expects.
shell="${ALTERION_SHELL_DIR:-$root/../alterion-open-app-shell}"
[ -f "$shell/Cargo.toml" ] || { echo "alterion-open-app-shell not found at $shell (set ALTERION_SHELL_DIR)" >&2; exit 1; }
target="x86_64-pc-windows-gnu"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
# Windows file version resources must be four numbers. A pre-release suffix
# like "-alpha" is meaningful to people and meaningless to the resource format,
# so it is kept in the display name and stripped from the numeric one.
numeric="${version%%-*}"
numeric="$numeric.0"
staging="$here/stage"
dist="$here/dist"

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
need() { command -v "$1" >/dev/null || { echo "missing: $1 ($2)" >&2; exit 1; }; }

step "Checking tools"
need cargo "rustup"
need makensis "nsis"
if ! rustup target list --installed | grep -qx "$target"; then
  echo "missing rust target $target" >&2
  echo "  rustup target add $target" >&2
  exit 1
fi
if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then
  echo "missing x86_64-w64-mingw32-gcc (mingw-w64-gcc)" >&2
  exit 1
fi

step "Building aos-app and aos-launcher $version for $target"
cd "$root"
# Both, from the one workspace, so the splash always matches the application
# it starts. The launcher finds the application beside itself.
#
# gpui's Direct3D renderer compiles its shaders with fxc.exe in a release
# build, and fxc only runs on Windows. Where there is none (a Linux box without
# it, the release workflow) GPUI_SHADERS_DIR names a directory of shaders
# already compiled on Windows, and gpui's build script takes them from there.
cargo build --release --target "$target" --package aos-app --package aos-launcher

step "Staging"
rm -rf "$staging"
mkdir -p "$staging" "$dist"
cp "$root/target/$target/release/alterion-open-sheets.exe" "$staging/"
cp "$root/target/$target/release/alterion-sheets-launcher.exe" "$staging/"
cp "$root/LICENSE" "$staging/LICENSE.txt"
cp "$root/README.md" "$staging/README.md"
cp "$here/installer.nsi" "$staging/installer.nsi"

step "Collecting runtime libraries"
# A binary built against the GNU toolchain can want a few MinGW libraries
# beside it. Which ones depends on the toolchain, so they are read out of the
# binaries rather than guessed at. Anything Windows provides is skipped; only
# the MinGW ones travel with us.
if command -v x86_64-w64-mingw32-objdump >/dev/null; then
  mingw_bin="$(dirname "$(command -v x86_64-w64-mingw32-gcc)")/../x86_64-w64-mingw32/bin"
  found=0
  while read -r dll; do
    src=""
    for dir in "$mingw_bin" /usr/x86_64-w64-mingw32/bin; do
      [ -f "$dir/$dll" ] && { src="$dir/$dll"; break; }
    done
    if [ -n "$src" ]; then
      cp "$src" "$staging/"
      echo "  bundled $dll"
      found=$((found + 1))
    else
      echo "  WARNING: $dll is needed and was not found" >&2
    fi
  done < <(for exe in "$staging"/*.exe; do
             x86_64-w64-mingw32-objdump -p "$exe" 2>/dev/null
           done \
            | sed -n 's/^\s*DLL Name: //p' | sort -u \
            | grep -iE '^(libgcc|libstdc\+\+|libwinpthread|libssp)' || true)
  [ "$found" -eq 0 ] && echo "  none needed, the binaries are self contained"
else
  echo "  objdump not found, skipping the check" >&2
fi

step "Building the icons"
# Two icons, not one. The application's icon belongs on the Start menu and the
# window; a spreadsheet opened through this application's ProgIDs wears the
# document artwork, so it looks like a document rather than like a second
# copy of the application. Both are generated from the Linux SVGs, so there is
# one source of truth for the artwork. A PNG beside an SVG wins, because
# somebody who added one meant it.
artwork() {
  local base="$root/packaging/linux/$1"
  for candidate in "$base.png" "$base.svg"; do
    [ -f "$candidate" ] && { printf '%s' "$candidate"; return 0; }
  done
  return 0
}
icon_src="$(artwork alterion-open-sheets)"
[ -n "$icon_src" ] || { echo "packaging/linux/alterion-open-sheets.svg is missing" >&2; exit 1; }
doc_src="$(artwork alterion-sheets-document)"
[ -n "$doc_src" ] || doc_src="$icon_src"

make_ico() {
  local src="$1" out="$2"
  if command -v magick >/dev/null; then
    # Windows wants several sizes inside one .ico.
    local tmp
    tmp="$(mktemp -d)"
    for size in 16 24 32 48 64 128 256; do
      magick -background none "$src" -resize "${size}x${size}" "$tmp/$size.png"
    done
    magick "$tmp"/*.png "$out"
    rm -rf "$tmp"
  elif command -v convert >/dev/null; then
    convert -background none "$src" -define icon:auto-resize=256,128,64,48,32,16 "$out"
  else
    echo "no imagemagick; the installer would have no icon. Install imagemagick and rerun." >&2
    exit 1
  fi
}

make_ico "$icon_src" "$staging/app.ico"
make_ico "$doc_src" "$staging/document.ico"

step "Building the installer"
cd "$staging"
mkdir -p dist
makensis -DVERSION="$version" -DFILEVERSION="$numeric" installer.nsi
mv dist/*.exe "$dist/"

step "Done"
ls -lh "$dist"
