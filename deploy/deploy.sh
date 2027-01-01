#!/usr/bin/env bash
# Build Trove for arm64 and copy it to ~/trove-app on the server. Then run there:
#   sudo sh trove-app/setup.sh
# SSH=... overrides the command used to reach the server.
# With --check, nothing is copied: the build is compared with one from scratch.
# With --out DIR, the files are put in DIR instead (GitHub Actions does this).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case ${1:-}:$# in
  :0 | --check:1 | --out:2) ;;
  *) echo "usage: deploy.sh [--check | --out DIR]" >&2; exit 2 ;;
esac

# The toolchain pinned by the flake. Nix is only asked again when the flake
# changes; a profile per version keeps its tools from being garbage-collected.
cache=${XDG_CACHE_HOME:-$HOME/.cache}/trove
key=$(cat "$repo/flake.nix" "$repo/flake.lock" | sha256sum | cut -c1-16)
devenv=$cache/env-$key.sh
if [ ! -f "$devenv" ] || [ ! -e "$cache/profile-$key" ]; then
  mkdir -p "$cache" "$tmp/flake"
  cp "$repo/flake.nix" "$repo/flake.lock" "$tmp/flake/"
  nix print-dev-env "path:$tmp/flake" --profile "$cache/profile-$key" >"$devenv.new"
  mv "$devenv.new" "$devenv"
fi
mkdir -p "$cache/home" "$cache/cargo"

# What Settings shows as the version: the last commit that changed what goes into
# the program, and its day. So one that changes only the README or a script
# gives the same bytes, and the server does not restart for it.
inputs=(src web Cargo.toml Cargo.lock flake.nix flake.lock)
version=$(git -C "$repo" log -1 --abbrev=7 --format=%h -- "${inputs[@]}" 2>/dev/null || true)
if [ -n "$version" ]; then
  [ -z "$(git -C "$repo" status --porcelain -- "${inputs[@]}")" ] || version+=+
  version+=" $(git -C "$repo" log -1 --format=%cs -- "${inputs[@]}")"
else
  version=unreleased
fi

# Builds the sources in $1. The same sources and flake.lock give the same bytes,
# wherever the sources are and whatever is set in your shell or ~/.cargo: the
# build starts from an empty environment and writes no local paths into the binary.
build() {
  env -i HOME="$cache/home" CARGO_HOME="$cache/cargo" TROVE_VERSION="$version" \
    "$(command -v bash)" --noprofile --norc -s "$devenv" "$1" <<'BUILD'
set -eo pipefail
devenv=$1 src=$2
# The dev environment expects a few basic tools to be there already.
PATH=/run/current-system/sw/bin:/usr/bin:/bin
source "$devenv" >/dev/null
export HOME=$CARGO_HOME/../home TMPDIR=/tmp
# The dev environment points this at a file that does not exist.
for certs in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt; do
  [ ! -f "$certs" ] || export SSL_CERT_FILE=$certs NIX_SSL_CERT_FILE=$certs
done

# Staleness goes by content, so that deleted and restored files count too.
digest() { find "$@" -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum; }
cd "$src/web"
deps=$(cat package.json package-lock.json | sha256sum)
if [ "$deps" != "$(cat node_modules/.trove-stamp 2>/dev/null)" ]; then
  npm ci --no-audit --no-fund
  echo "$deps" >node_modules/.trove-stamp
fi
web=$(echo "$deps"; digest src public index.html ./*.js)
if [ ! -f dist/index.html ] || [ "$web" != "$(cat node_modules/.trove-built 2>/dev/null)" ]; then
  npm run build
  echo "$web" >node_modules/.trove-built
  # Cargo does not notice files added to dist/, so make it look at the interface.
  touch ../src/web.rs
fi

cd "$src"
# rust-lld links twice as fast as the C compiler's linker.
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
# Unit separators, as CARGO_ENCODED_RUSTFLAGS wants: paths may contain spaces.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$CARGO_HOME=/cargo"$'\x1f'"--remap-path-prefix=$src=/trove"
export CFLAGS_aarch64_unknown_linux_musl="-ffile-prefix-map=$CARGO_HOME=/cargo -ffile-prefix-map=$src=/trove"
cargo build --locked --profile deploy --target aarch64-unknown-linux-musl
BUILD
}
binary=target/aarch64-unknown-linux-musl/deploy/trove

# Copied before the first build, so that both builds see the same sources.
if [ "${1:-}" = --check ]; then
  mkdir "$tmp/clean"
  tar -C "$repo" --exclude=web/node_modules --exclude=web/dist -c \
    flake.nix flake.lock Cargo.toml Cargo.lock src web | tar -x -C "$tmp/clean"
fi

build "$repo"
sum=$(sha256sum "$repo/$binary" | cut -d' ' -f1)
echo "trove sha256 $sum"

if [ "${1:-}" = --check ]; then
  echo "Building again from scratch to compare (about a minute)..."
  build "$tmp/clean"
  if cmp "$repo/$binary" "$tmp/clean/$binary"; then
    echo "Reproducible: the build from scratch is identical."
  else
    echo "NOT reproducible. 'rm -r target web/dist' and check again." >&2
    exit 1
  fi
  exit
fi

bundle=$tmp/bundle
[ "${1:-}" != --out ] || bundle=$2
mkdir -p "$bundle"
cp "$repo/$binary" "$here"/{setup,ai,vaultwarden,syncthing,bridges,update,workspace}.sh "$here"/{trove,trove-update}.initd "$bundle/"
[ "${1:-}" != --out ] || exit 0
tar -C "$tmp/bundle" -c . |
  "${SSH:-$repo/s7/ssh.sh}" 'rm -rf trove-app && mkdir trove-app && tar -x -C trove-app && ls trove-app'
