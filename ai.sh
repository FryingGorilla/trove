#!/bin/sh
# Installs the official Claude Code and Codex programs, at exactly these
# versions. To update, change a version and its checksum.
set -eu
claude=2.1.358
claude_sum=a2230d0f55f27861ab333ed08f6ca78b995e67e7834e4de0f19c07c3f909ae96
codex=0.180.0
codex_sum=4ed8e88d543f90fb5d695303f739f3ec50a515cf1d8cf04f6c24e3d5c9b7409c
# Runs the tools Codex is given; released with it.
host_sum=e8bf862489d767f387807ddfd3b1c2c5fd51ecfba38d9fc432a35c83b92590e8
dest=${DEST:-/usr/local/bin}
tmp=$(mktemp -d -p "${TMPDIR:-/var/tmp}")
trap 'rm -rf "$tmp"' EXIT

# get NAME VERSION URL SHA256 [archive member]
get() {
	if [ -x "$dest/$1" ] && "$dest/$1" --version 2>/dev/null | grep -qF "$2"; then
		echo "$1 $2 is installed."
		return
	fi
	echo "Downloading $1 $2..."
	wget -qO "$tmp/$1" "$3"
	echo "$4  $tmp/$1" | sha256sum -c -s || { echo "$1: wrong checksum" >&2; exit 1; }
	if [ -n "${5:-}" ]; then
		tar -xzf "$tmp/$1" -C "$tmp" "$5"
		mv "$tmp/$5" "$tmp/$1"
	fi
	install -m 755 "$tmp/$1" "$dest/$1"
}

apk add -q libgcc libstdc++ ripgrep 2>/dev/null || [ -n "${DEST:-}" ]
get claude "$claude" "https://downloads.claude.ai/claude-code-releases/$claude/linux-arm64-musl/claude" "$claude_sum"
get codex "$codex" "https://github.com/openai/codex/releases/download/rust-v$codex/codex-aarch64-unknown-linux-musl.tar.gz" \
	"$codex_sum" codex-aarch64-unknown-linux-musl
# It has no version to print: the checksum of its archive is remembered instead.
if [ ! -x "$dest/codex-code-mode-host" ] || [ "$(cat "$dest/.codex-host" 2>/dev/null)" != "$host_sum" ]; then
	rm -f "$dest/codex-code-mode-host"
	get codex-code-mode-host "$codex" "https://github.com/openai/codex/releases/download/rust-v$codex/codex-code-mode-host-aarch64-unknown-linux-musl.tar.gz" \
		"$host_sum" codex-code-mode-host-aarch64-unknown-linux-musl
	echo "$host_sum" >"$dest/.codex-host"
fi
