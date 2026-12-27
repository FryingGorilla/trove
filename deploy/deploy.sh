#!/usr/bin/env bash
# Build Trove for arm64 and copy it to ~/trove-app on the server. Then run there:
#   sudo sh trove-app/setup.sh
# SSH=... overrides the command used to reach the server.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/src" "$tmp/bundle"
# Build from a copy of just the sources: it works before anything is committed,
# and private files never end up in the Nix store.
tar -C "$repo" --exclude=node_modules --exclude=dist -c \
  flake.nix flake.lock Cargo.toml Cargo.lock src web | tar -x -C "$tmp/src"
nix build "path:$tmp/src#arm64" -o "$tmp/result"
cp "$tmp/result/bin/trove" "$here/setup.sh" "$here/trove.initd" "$tmp/bundle/"
tar -C "$tmp/bundle" -c . |
  "${SSH:-$repo/s7/ssh.sh}" 'rm -rf trove-app && mkdir trove-app && tar -x -C trove-app && ls trove-app'
