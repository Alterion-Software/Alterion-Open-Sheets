#!/usr/bin/env bash
# Cut a release: build what this machine can build, then publish it.
#
#   packaging/release.sh --build            build artefacts only
#   packaging/release.sh --tag              create and push the git tag
#   packaging/release.sh --publish          upload to GitLab (and GitHub, if set)
#   packaging/release.sh --all              all three, in that order
#   packaging/release.sh --manifest         re-read the release and republish
#                                           SHA256SUMS and `latest`
#
# Run --manifest LAST, after the macOS image has been built on a Mac and
# uploaded. It lands after the release exists, so a checksum file written
# during --publish is missing exactly the artefact people most need to verify.
#
# Everything sensitive or not yet known comes from the environment and is never
# read from or written to a file:
#
#   GITLAB_TOKEN       needs api scope (Release: Create, Package: Create)
#   GITLAB_PROJECT_ID  the numeric id of alterion-software/alterion-open-sheets
#   GITHUB_REPO        optional, owner/name of a GitHub mirror to publish to
#   GITHUB_TOKEN       optional, or use an already authenticated `gh`
#
# Set them for one command rather than exporting them into your shell history:
#
#   GITLAB_TOKEN=... GITLAB_PROJECT_ID=... packaging/release.sh --all
#
# The version is read from the workspace Cargo.toml. There is no flag to
# override it: two sources of truth for a version number is how a release ends
# up labelled one thing and containing another.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
dist="$root/target/release-artifacts"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
tag="v$version"

name="alterion-open-sheets"
pretty="Alterion Open Sheets"
# The generic package every artefact is uploaded under. The application's
# update check reads from this package, so the name must match what it asks
# for, exactly.
package="$name"

# TODO: the numeric GitLab project id of alterion-software/alterion-open-sheets
# is not known yet. Find it on the project's main page (under the name) or in
# Settings, General, and pass it as GITLAB_PROJECT_ID. It is deliberately not
# written here until it is known: a wrong id uploads into somebody else's
# project or fails with a 404 that reads like a token problem.
gitlab_project="${GITLAB_PROJECT_ID:-}"
github_repo="${GITHUB_REPO:-}"

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$1" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }

# Anything that talks to GitLab calls this first, so a missing id fails with
# an explanation rather than a curl error.
gitlab_api() {
  if [ -z "$gitlab_project" ]; then
    die "GITLAB_PROJECT_ID is not set. It is the numeric id of the
       alterion-software/alterion-open-sheets project, shown on the project's
       main page and under Settings, General. Run for example:
         GITLAB_TOKEN=... GITLAB_PROJECT_ID=12345678 packaging/release.sh --publish"
  fi
  case "$gitlab_project" in
    *[!0-9]*) die "GITLAB_PROJECT_ID must be the numeric project id, got '$gitlab_project'" ;;
  esac
  [ -n "${GITLAB_TOKEN:-}" ] || die "GITLAB_TOKEN is not set; it needs api scope"
  printf 'https://gitlab.com/api/v4/projects/%s' "$gitlab_project"
}

gitlab_upload() {
  local api="$1" file="$2" slot="$3"
  curl --fail --silent --show-error \
       --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
       --upload-file "$file" \
       "$api/packages/generic/$package/$slot/$(basename "$file")" >/dev/null
}

# Hash everything in a directory except the two files that describe it. `*`
# is expanded before the redirection truncates SHA256SUMS, so hashing `*`
# blind would list a zero-length SHA256SUMS as though it were an artefact.
checksum_dir() {
  local dir="$1"
  ( cd "$dir" && rm -f SHA256SUMS && \
    find . -maxdepth 1 -type f ! -name SHA256SUMS ! -name latest -printf '%P\n' \
    | sort | xargs -r sha256sum -- > SHA256SUMS )
}

do_build=0 do_tag=0 do_publish=0 do_manifest=0
for arg in "$@"; do
  case "$arg" in
    --build)    do_build=1 ;;
    --tag)      do_tag=1 ;;
    --publish)  do_publish=1 ;;
    --all)      do_build=1; do_tag=1; do_publish=1 ;;
    --manifest) do_manifest=1 ;;
    -h|--help)  sed -n '2,29p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)          die "unknown option: $arg" ;;
  esac
done
[ $((do_build + do_tag + do_publish + do_manifest)) -gt 0 ] || die "nothing to do; try --all or --help"

# Fail before building anything if the publish step cannot possibly work.
if [ "$do_publish" = 1 ] || [ "$do_manifest" = 1 ]; then
  gitlab_api >/dev/null
fi

# ---------------------------------------------------------------- build

if [ "$do_build" = 1 ]; then
  step "Checking the tree is releasable"
  # A release built from a dirty tree cannot be reproduced from its tag, and
  # the tag is the only thing anyone downloading it will have.
  [ -z "$(git -C "$root" status --porcelain)" ] || die "uncommitted changes; commit them first"

  cargo test --workspace --manifest-path "$root/Cargo.toml"
  cargo clippy --workspace --all-targets --manifest-path "$root/Cargo.toml" -- -D warnings

  rm -rf "$dist"
  mkdir -p "$dist"

  step "Linux binary"
  # The application and the launcher the menu entry starts, both from the one
  # workspace, so the splash always matches the application it starts. The
  # tarball also carries the desktop files, so install.sh works on its own.
  cargo build --release -p aos-app -p aos-launcher --manifest-path "$root/Cargo.toml"
  linux="$dist/$name-$version-x86_64-linux.tar.gz"
  tar -czf "$linux" \
      -C "$root/target/release" "$name" alterion-sheets-launcher \
      -C "$root/packaging/linux" "$name.desktop" \
                                 "$name.svg" \
                                 "$name.xml" \
                                 alterion-sheets-document.svg
  echo "  $linux"

  step "Windows installer"
  # Cross-builds from Linux, so it runs here. If the toolchain is missing, say
  # so rather than shipping a release that quietly has no Windows download.
  if "$root/packaging/windows/build-installer.sh"; then
    # By name, not by glob: that directory keeps every installer ever built.
    setup="$root/packaging/windows/dist/AlterionOpenSheets-$version-setup.exe"
    if [ -f "$setup" ]; then
      cp "$setup" "$dist/"
      echo "  $(basename "$setup")"
    else
      warn "the installer built but $setup was not found"
    fi
  else
    warn "Windows installer failed; the release will have no Windows download"
  fi

  step "macOS disk image"
  # Apple's SDK cannot be redistributed, so this is the one artefact that has
  # to be built on a Mac. On Linux it is skipped, not failed.
  if [ "$(uname -s)" = "Darwin" ]; then
    "$root/packaging/macos/build-dmg.sh"
    cp "$root/packaging/macos/dist/AlterionOpenSheets-$version.dmg" "$dist/"
  else
    warn "not on macOS, skipping the .dmg; build it there with packaging/macos/build-dmg.sh, upload it, then run --manifest"
  fi

  step "Checksums and the version marker"
  # `latest` is the only file a running app fetches on a routine check, so it
  # holds the version and nothing else. SHA256SUMS is the manifest: which
  # platforms have a build, what each is called, and what it must hash to.
  printf '%s\n' "$version" > "$dist/latest"
  checksum_dir "$dist"
  cat "$dist/SHA256SUMS"
fi

# ---------------------------------------------------------------- tag

if [ "$do_tag" = 1 ]; then
  step "Tagging $tag"
  if git -C "$root" rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    warn "$tag already exists locally, leaving it alone"
  else
    # An annotated tag carries a message and an author; a lightweight one is
    # just a moving pointer, which is not what a release should hang off.
    git -C "$root" tag -a "$tag" -m "$pretty $version"
  fi
  git -C "$root" push origin "$tag"
fi

# The two descriptor files also go to a FIXED slot, under the literal version
# "latest". That slot is the only address a running app has to know, and no
# release semantics (prerelease flags, permalinks) can move it.
publish_descriptors_to_fixed_slot() {
  local dir="$1" api
  api="$(gitlab_api)"
  local f
  for f in latest SHA256SUMS; do
    gitlab_upload "$api" "$dir/$f" latest
    echo "  fixed slot updated: $f"
  done
}

# ---------------------------------------------------------------- publish

# The release notes are the section of the changelog for this version, so the
# two can never drift apart.
notes_for() {
  awk -v want="## $version" '
    $0 == want { on = 1; next }
    on && /^## / { exit }
    on { print }
  ' "$root/CHANGELOG.md"
}

if [ "$do_publish" = 1 ]; then
  [ -d "$dist" ] || die "no artefacts in $dist; run --build first"
  notes="$(notes_for)"
  [ -n "$notes" ] || die "no '## $version' section in CHANGELOG.md"

  step "GitLab"
  api="$(gitlab_api)"
  links=()
  for f in "$dist"/*; do
    base="$(basename "$f")"
    # The generic package registry is what a release asset links to; the
    # release itself only holds links, never bytes.
    gitlab_upload "$api" "$f" "$version"
    links+=("$(jq -n --arg name "$base" \
                     --arg url "$api/packages/generic/$package/$version/$base" \
                     '{name:$name, url:$url}')")
    echo "  uploaded $base"
  done
  printf '%s\n' "${links[@]}" | jq -s \
      --arg tag "$tag" --arg name "$pretty $version" --arg desc "$notes" \
      '{tag_name:$tag, name:$name, description:$desc, assets:{links:.}}' \
  | curl --fail --silent --show-error \
         --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
         --header "Content-Type: application/json" \
         --data @- "$api/releases" >/dev/null
  echo "  release created"
  publish_descriptors_to_fixed_slot "$dist"

  step "GitHub"
  if [ -z "$github_repo" ]; then
    echo "  GITHUB_REPO not set, no mirror to publish to"
  elif command -v gh >/dev/null && { [ -n "${GITHUB_TOKEN:-}" ] || gh auth status >/dev/null 2>&1; }; then
    # Published as the latest release, not a prerelease, even though the
    # version carries an -alpha suffix: a prerelease is hidden from
    # /releases/latest/, the opposite of what a release meant to be installed
    # should be.
    gh release create "$tag" "$dist"/* \
       --repo "$github_repo" \
       --title "$pretty $version" \
       --notes "$notes" \
       --latest
    echo "  release created"
  else
    warn "GITHUB_REPO is set but there is no authenticated gh and no GITHUB_TOKEN, skipping GitHub"
  fi
fi

# ---------------------------------------------------------------- manifest

# Re-read what is actually in the GitLab package for this version and
# republish the two files that describe it. The hashes are computed from the
# downloaded files, never copied from anywhere: a checksum not derived from the
# bytes it describes is decoration.
if [ "$do_manifest" = 1 ]; then
  command -v jq >/dev/null || die "jq is needed to read the package listing"
  api="$(gitlab_api)"
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT

  step "Reading what is in $package $version"
  package_id="$(curl --fail --silent --show-error \
                     --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
                     "$api/packages?package_type=generic&package_name=$package&package_version=$version" \
                | jq -r --arg v "$version" '[.[] | select(.version == $v)][0].id // empty')"
  [ -n "$package_id" ] || die "no generic package $package $version on GitLab; run --publish first"

  curl --fail --silent --show-error \
       --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
       "$api/packages/$package_id/package_files?per_page=100" \
  | jq -r '.[].file_name' | sort -u \
  | while read -r file; do
      case "$file" in SHA256SUMS|latest) continue ;; esac
      curl --fail --silent --show-error \
           --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
           -o "$work/$file" \
           "$api/packages/generic/$package/$version/$file"
      echo "  $file"
    done
  [ -n "$(ls -A "$work")" ] || die "no artefacts in that package"

  step "Rebuilding SHA256SUMS and latest"
  printf '%s\n' "$version" > "$work/latest"
  checksum_dir "$work"
  cat "$work/SHA256SUMS"

  step "Republishing"
  for f in SHA256SUMS latest; do
    gitlab_upload "$api" "$work/$f" "$version"
    echo "  GitLab updated: $f"
  done
  publish_descriptors_to_fixed_slot "$work"

  if [ -n "$github_repo" ] && command -v gh >/dev/null; then
    gh release upload "$tag" "$work/SHA256SUMS" "$work/latest" \
       --repo "$github_repo" --clobber
    echo "  GitHub updated"
  fi
fi

step "Done"
echo "Artefacts: $dist"
