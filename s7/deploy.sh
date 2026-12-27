#!/usr/bin/env bash
# Build the warning screen and copy it, the setup script and the local packages
# to ~/trove on the phone. Then run there: sudo sh trove/setup.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$HOME/.local/share/trove-s7
[ -d "$work/packages/aarch64" ] || { echo "No packages: run build.sh first" >&2; exit 1; }
bundle=$(mktemp -d)
trap 'rm -rf "$bundle"' EXIT
(cd "$here/unplugged" && CGO_ENABLED=0 GOOS=linux GOARCH=arm64 \
  nix shell nixpkgs#go -c go build -trimpath -ldflags='-s -w' -o "$bundle/unplugged" .)
cp "$here/setup.sh" "$here/unplugged/unplugged.initd" "$bundle/"
cp -r "$work/packages" "$bundle/"
tar -C "$bundle" -c . | "$here/ssh.sh" 'rm -rf trove && mkdir trove && tar -x -C trove && ls trove'
