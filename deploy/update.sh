#!/bin/sh
# Installed by setup.sh as /usr/local/sbin/trove-update and run as root by the
# trove-update service: installs the newest build that GitHub Actions put on the
# repository's "release" branch. Only the program is replaced, and nothing that
# is downloaded runs as root. A build that does not come up is taken back out,
# with the database as it was before it.
set -eu

if [ "${1:-}" = --watch ]; then
	while :; do
		sh "$0" || true
		sleep 120
	done
fi

dir=${TROVE_DEPLOY:-/var/lib/trove-deploy}
bin=${TROVE_BIN:-/usr/local/bin/trove}
data=${TROVE_DATA:-/var/lib/trove}
url=${TROVE_URL:-http://127.0.0.1:8080/}
remote=${TROVE_REMOTE:-git@github.com:FryingGorilla/trove.git}
service=${TROVE_SERVICE:-rc-service trove}
tries=${TROVE_TRIES:-20}
export GIT_SSH_COMMAND="ssh -i $dir/key -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$dir/known_hosts -o ConnectTimeout=20"
# GitHub's published host key: https://api.github.com/meta
[ -f "$dir/known_hosts" ] || echo "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl" >"$dir/known_hosts"

say() { echo "$(date '+%F %T') $*"; }

head=$(git ls-remote "$remote" refs/heads/release)
commit=${head%%[!0-9a-f]*}
# Nothing built yet, or seen before (installed or refused).
[ -n "$commit" ] && [ "$commit" != "$(cat "$dir/seen" 2>/dev/null)" ] || exit 0
# A fresh copy each time, so old builds do not pile up.
rm -rf "$dir/repo"
git clone -q --depth 1 --branch release "$remote" "$dir/repo"
(cd "$dir/repo" && sha256sum -c SHA256SUMS >/dev/null) || { say "the download is damaged"; exit 1; }
if cmp -s "$dir/repo/trove" "$bin"; then
	echo "$commit" >"$dir/seen"
	exit 0
fi
version=$(cat "$dir/repo/VERSION")
say "installing $version"

up() {
	n=0
	while [ $n -lt "$tries" ]; do
		sleep 3
		wget -q -T 5 -O /dev/null "$url" 2>/dev/null && return 0
		n=$((n + 1))
	done
	return 1
}
database="trove.db trove.db-wal trove.db-shm"

$service stop
# However this ends, leave Trove running.
trap '$service start >/dev/null 2>&1 || true' EXIT
rm -rf "$dir/previous"
mkdir -m 700 "$dir/previous"
cp -p "$bin" "$dir/previous/trove"
for f in $database; do
	if [ -f "$data/$f" ] && [ ! -L "$data/$f" ]; then cp -p "$data/$f" "$dir/previous/$f"; fi
done
cp "$dir/repo/trove" "$bin.new"
chmod 755 "$bin.new"
mv "$bin.new" "$bin"
$service start || true
if up; then
	say "now running $version"
else
	say "$version did not come up: going back"
	$service stop || true
	cp -p "$dir/previous/trove" "$bin"
	for f in $database; do
		rm -f "$data/$f"
		if [ -f "$dir/previous/$f" ]; then cp -p "$dir/previous/$f" "$data/$f"; fi
	done
	$service start || true
	up || say "the previous version does not come up either"
fi
echo "$commit" >"$dir/seen"
