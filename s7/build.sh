#!/usr/bin/env bash
# Build the postmarketOS image for the S7 edge. No sudo needed.
# Output: ~/.local/share/trove-s7/out/{boot.img,samsung-hero2lte.img}
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export TROVE_S7=$HOME/.local/share/trove-s7
pmaports_commit=86fd37f5fdd1892995514042d45a523c3bb11c00
pmbootstrap_tag=3.13.1
mkdir -p "$TROVE_S7"
cd "$TROVE_S7"
[ -d pmbootstrap ] || git clone -q --depth 1 --branch "$pmbootstrap_tag" \
  https://gitlab.nura.eco/nura/pmbootstrap.git pmbootstrap
[ -d pmaports ] || git clone -q https://gitlab.nura.eco/nura/pmaports.git pmaports
git -C pmaports checkout -q -B main "$pmaports_commit"
git -C pmaports branch -q --set-upstream-to=origin/main main
git -C pmaports checkout -q -- . && git -C pmaports clean -qfd
git -C pmaports apply "$here/pmaports.patch"
[ -f password ] || (umask 077; od -An -N6 -tx1 /dev/urandom | tr -d ' \n' >password)
cp "$HOME/.ssh/trove_s7.pub" phone_key.pub
cp "$here/guest.sh" .
tar -cf sources.tar pmaports pmbootstrap
rm -f build.log vm.qcow2 # start clean: a reused VM loses its ARM emulation setup
rm -rf out
nix build --impure -f "$here/vm.nix" -o vm
NIX_DISK_IMAGE=$TROVE_S7/vm.qcow2 ./vm/bin/run-nixos-vm >console.log 2>&1
test -f out/boot.img && ls -l out
