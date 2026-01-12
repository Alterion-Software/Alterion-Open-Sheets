#!/usr/bin/env bash
# Install Alterion Open Sheets on Linux.
#
#   ./install.sh              install for the current user, under ~/.local
#   ./install.sh --system     install for everyone (needs sudo)
#   ./install.sh --build      build from source instead of downloading
#   ./install.sh --uninstall  remove it again
#
# On Arch this points at the AUR package instead, so pacman owns the files and
# can remove them cleanly. Everywhere else it drops the binaries into place
# along with the desktop entry, the icons and the file type list.
#
# Spreadsheet types are listed, never taken over: nothing here makes this the
# default application for .xlsx, .csv or anything else.

set -euo pipefail

name="alterion-open-sheets"
# The splash that checks for an update, starts the editor and fades once its
# window is ready. The menu entry starts this rather than the editor.
launcher="alterion-sheets-launcher"
pretty="Alterion Open Sheets"
docicon_name="alterion-sheets-document"

# Releases live in GitLab's generic package registry. The project is named by
# its URL-encoded path, which the API accepts in place of the numeric id, so a
# download needs no token and no id.
gitlab_project="alterion-software%2Falterion-open-sheets"

mode=user
action=install
from_source=0

for arg in "$@"; do
  case "$arg" in
    --system)    mode=system ;;
    --user)      mode=user ;;
    --build)     from_source=1 ;;
    --uninstall) action=uninstall ;;
    -h|--help)   sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)           echo "unknown option: $arg" >&2; exit 1 ;;
  esac
done

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$1" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# The version this script installs is the workspace's own when it sits in a
# checkout, so the two cannot disagree. A copy downloaded on its own falls
# back to the one written here.
version="0.1.0-alpha"
if [ -f "$here/Cargo.toml" ]; then
  from_cargo="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/Cargo.toml" | head -1)"
  [ -n "$from_cargo" ] && version="$from_cargo"
fi

# Run one command as root, but only when it is actually needed.
#
# The whole script is deliberately not re-run under sudo: it would build as
# root and leave root owned files scattered through the checkout. The binary is
# produced as the person running it, and only the placement of files under
# /usr asks for a password.
as_root() {
  if [ "$mode" != system ] || [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null; then
    sudo -- "$@"
  elif command -v pkexec >/dev/null; then
    pkexec "$@"
  else
    die "installing for all users needs root, and neither sudo nor pkexec is installed"
  fi
}

if [ "$mode" = system ]; then
  prefix=/usr/local
else
  prefix="$HOME/.local"
fi
bindir="$prefix/bin"
sharedir="$prefix/share"

refresh_caches() {
  command -v update-desktop-database >/dev/null && as_root update-desktop-database "$sharedir/applications" 2>/dev/null || true
  command -v update-mime-database    >/dev/null && as_root update-mime-database "$sharedir/mime" 2>/dev/null || true
  command -v gtk-update-icon-cache   >/dev/null && as_root gtk-update-icon-cache -qtf "$sharedir/icons/hicolor" 2>/dev/null || true
}

# ---------------------------------------------------------------- uninstall

if [ "$action" = uninstall ]; then
  step "Removing $pretty"
  as_root rm -fv "$bindir/$name" "$bindir/$launcher" \
         "$sharedir/applications/$name.desktop" \
         "$sharedir/icons/hicolor/scalable/apps/$name.svg" \
         "$sharedir/icons/hicolor/scalable/mimetypes/$docicon_name.svg" \
         "$sharedir/mime/packages/$name.xml" 2>/dev/null || true
  refresh_caches
  echo
  echo "Removed. Your spreadsheets and settings were left alone:"
  echo "  ${XDG_CONFIG_HOME:-$HOME/.config}/$name/"
  exit 0
fi

# ------------------------------------------------------------ arch shortcut

if [ "$from_source" -eq 0 ] && command -v pacman >/dev/null && command -v makepkg >/dev/null; then
  cat <<MSG

This looks like an Arch based system. Building the package instead means
pacman owns the files and can remove them cleanly later:

    cd packaging/aur && makepkg -si

Carrying on with the plain install; pass --build to compile from source.
MSG
fi

# ------------------------------------------------------------- dependencies

step "Checking what the application needs"
missing=()
# The window is drawn by gpui, which talks to the display through xcb or
# Wayland and xkbcommon, and finds its fonts through fontconfig. They are
# checked by asking the loader, which is the same question the binary asks
# when it starts.
#
# The cache is read once into a variable rather than piped per library: piping
# into `grep -q` lets grep exit early, ldconfig dies of SIGPIPE, and with
# `pipefail` a library that is present reads as missing.
cache="$(ldconfig -p 2>/dev/null || true)"
for lib in libxcb.so.1 libxkbcommon.so.0 libxkbcommon-x11.so.0 libfontconfig.so.1; do
  case "$cache" in
    *"$lib"*) ;;
    *) missing+=("$lib") ;;
  esac
done

if [ ${#missing[@]} -gt 0 ]; then
  warn "these shared libraries are not installed: ${missing[*]}"
  echo "  Arch      sudo pacman -S libxcb libxkbcommon libxkbcommon-x11 fontconfig wayland"
  echo "  Debian    sudo apt install libxcb1 libxkbcommon0 libxkbcommon-x11-0 libfontconfig1 libwayland-client0"
  echo "  Fedora    sudo dnf install libxcb libxkbcommon libxkbcommon-x11 fontconfig libwayland-client"
  echo
  echo "  Install them first, or the application will not start."
  printf "  Carry on anyway? [y/N] "
  read -r reply
  [ "$reply" = y ] || [ "$reply" = Y ] || exit 1
else
  echo "  everything it needs is present"
fi

# ------------------------------------------------------------------- binary

place() { as_root install -Dm"$1" "$2" "$3"; }
as_root mkdir -p "$bindir" "$sharedir/applications" \
         "$sharedir/icons/hicolor/scalable/apps" \
         "$sharedir/icons/hicolor/scalable/mimetypes" \
         "$sharedir/mime/packages"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

if [ "$from_source" -eq 1 ]; then
  step "Building from source"
  command -v cargo >/dev/null || die "cargo not found; install Rust from https://rustup.rs"
  [ -f "$here/Cargo.toml" ] || die "--build has to be run from a checkout of the source"
  ( cd "$here" && cargo build --release --package aos-app --package aos-launcher )
  place 755 "$here/target/release/$name" "$bindir/$name"
  place 755 "$here/target/release/$launcher" "$bindir/$launcher"
else
  step "Downloading $version"
  arch="$(uname -m)"
  [ "$arch" = "x86_64" ] || die "no prebuilt binary for $arch; rerun with --build to compile it"

  # The name has to match what packaging/release.sh publishes, exactly: a
  # versioned tarball carrying both binaries and the desktop files together.
  archive="$name-$version-x86_64-linux.tar.gz"
  base="https://gitlab.com/api/v4/projects/$gitlab_project/packages/generic/$name/$version"

  fetch() {
    if command -v curl >/dev/null; then
      curl -fL --progress-bar -o "$2" "$1"
    elif command -v wget >/dev/null; then
      wget -q --show-progress -O "$2" "$1"
    else
      die "neither curl nor wget is installed"
    fi
  }

  fetch "$base/$archive" "$tmp/$archive" \
    || die "could not download $archive; rerun with --build to compile it instead"
  [ -s "$tmp/$archive" ] || die "the download was empty"

  # Verify before unpacking, not after. SHA256SUMS is published beside the
  # artefacts; this proves the download matches what was published. It does
  # not prove who published it, which is what HTTPS to gitlab.com is for.
  step "Verifying the download"
  if fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" 2>/dev/null && [ -s "$tmp/SHA256SUMS" ]; then
    if command -v sha256sum >/dev/null; then
      ( cd "$tmp" && grep " $archive\$" SHA256SUMS | sha256sum -c - ) \
        || die "checksum mismatch; the download is corrupt or has been tampered with"
      echo "  checksum matches the published SHA256SUMS"
    else
      warn "sha256sum is not installed, so the download could not be verified"
    fi
  else
    warn "SHA256SUMS could not be fetched, so the download could not be verified"
  fi

  step "Unpacking"
  mkdir -p "$tmp/unpacked"
  tar -xzf "$tmp/$archive" -C "$tmp/unpacked"
  [ -f "$tmp/unpacked/$name" ] || die "the archive did not contain $name"
  head -c 4 "$tmp/unpacked/$name" | grep -q "ELF" || die "that is not a Linux binary; the download may have failed"
  place 755 "$tmp/unpacked/$name" "$bindir/$name"
  if [ -f "$tmp/unpacked/$launcher" ]; then
    place 755 "$tmp/unpacked/$launcher" "$bindir/$launcher"
  fi
  # The tarball carries the desktop files too, which matters when this script
  # was downloaded on its own rather than as part of a checkout.
  downloaded="$tmp/unpacked"
fi
echo "  installed $bindir/$name"
[ -x "$bindir/$launcher" ] && echo "  installed $bindir/$launcher"

# ------------------------------------------------------- desktop integration

step "Registering with the desktop"
assets=""
[ -d "$here/packaging/linux" ] && assets="$here/packaging/linux"
[ -z "$assets" ] && [ -n "${downloaded:-}" ] && [ -f "$downloaded/$name.desktop" ] && assets="$downloaded"

if [ -n "$assets" ]; then
  # The desktop entry names the launcher by its full path. A menu entry does
  # not get a shell's PATH, and on a session where ~/.local/bin is not on it a
  # bare `Exec=alterion-sheets-launcher` is an entry that does nothing when
  # clicked. This script has just placed the binary and knows where it is.
  # Without a launcher the entry starts the editor directly.
  start="$name"
  [ -x "$bindir/$launcher" ] && start="$launcher"
  sed "s|^Exec=$launcher |Exec=$bindir/$start |" "$assets/$name.desktop" > "$tmp/$name.desktop"
  place 644 "$tmp/$name.desktop"   "$sharedir/applications/$name.desktop"
  place 644 "$assets/$name.svg"    "$sharedir/icons/hicolor/scalable/apps/$name.svg"
  place 644 "$assets/$name.xml"    "$sharedir/mime/packages/$name.xml"
  # The document artwork goes in under its own name, not under a MIME type's
  # name. Installing it as `text-csv.svg` and the like would swap the icon
  # every spreadsheet on the machine wears, which is a default this
  # application has no business changing.
  if [ -f "$assets/$docicon_name.svg" ]; then
    place 644 "$assets/$docicon_name.svg" \
      "$sharedir/icons/hicolor/scalable/mimetypes/$docicon_name.svg"
  fi
  echo "  desktop entry, icons and the spreadsheet types installed"
else
  warn "packaging/linux was not found beside this script, so only the binaries were installed"
  warn "the application will still run; it just will not appear in your menu"
fi

refresh_caches

# ------------------------------------------------------------------- finish

step "Done"
echo "  $pretty $version is installed."
echo
case ":$PATH:" in
  *":$bindir:"*)
    echo "  Run it with:  $launcher"
    ;;
  *)
    warn "$bindir is not on your PATH, so the command will not be found yet"
    echo "  Add it with:"
    echo "      echo 'export PATH=\"\$PATH:$bindir\"' >> ~/.bashrc"
    echo "  or launch it from your application menu, which works either way."
    ;;
esac
echo
echo "  It now appears under \"Open with\" for .xlsx, .xls, .ods, .csv and .tsv"
echo "  files, but it is not the default for any of them. To make it the default,"
echo "  choose it in your file manager's \"Open with\" dialog, or run for example:"
echo "      xdg-mime default $name.desktop application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
echo
echo "  Uninstall with:  ./install.sh --$mode --uninstall"
