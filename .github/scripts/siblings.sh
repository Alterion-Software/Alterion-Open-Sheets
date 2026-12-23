#!/usr/bin/env bash
# Put alterion-open-app-shell beside the checkout, where this workspace's
# Cargo.toml files look for it.
#
# The application is built on the shell, and the shell holds the patched
# copies of gpui every Alterion application builds against. It is a path
# dependency that points out of this repository, at ../alterion-open-app-shell,
# so a checkout of this repository alone does not build. On a developer
# machine it is already there; on a runner it is cloned here.
#
#   ALTERION_SHELL_REPO   git URL of alterion-open-app-shell
#   ALTERION_SHELL_REF    branch or tag of the shell (default: its HEAD)
#   SIBLINGS_TOKEN        (secret) read token, only if the shell is private
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
dest="$(dirname "$root")/alterion-open-app-shell"

if [ -f "$dest/Cargo.toml" ]; then
  echo "alterion-open-app-shell already at $dest"
  exit 0
fi
if [ -z "${ALTERION_SHELL_REPO:-}" ]; then
  echo "::error::this repository builds against alterion-open-app-shell at $dest, and no repository variable says where to clone it from. Set ALTERION_SHELL_REPO under Settings > Secrets and variables > Actions > Variables."
  exit 1
fi
args=(clone --depth 1)
[ -n "${ALTERION_SHELL_REF:-}" ] && args+=(--branch "$ALTERION_SHELL_REF")
if [ -n "${SIBLINGS_TOKEN:-}" ]; then
  # Through a credential helper rather than in the URL, so the token is never
  # part of a command line, a remote's config or the log.
  # shellcheck disable=SC2016
  git -c credential.helper='!f() { echo username=oauth2; echo "password=$SIBLINGS_TOKEN"; }; f' \
    "${args[@]}" "$ALTERION_SHELL_REPO" "$dest"
else
  git "${args[@]}" "$ALTERION_SHELL_REPO" "$dest"
fi
echo "alterion-open-app-shell $(git -C "$dest" rev-parse --short HEAD) at $dest"
