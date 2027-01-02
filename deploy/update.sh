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

say() { echo "$(date '+%F %T') $*"; }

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

# A new watcher may start while the last poll is still finishing.
if ! command -v flock >/dev/null; then
	busybox --list | grep -qx flock || { say "need flock or the BusyBox flock applet"; exit 1; }
	flock() { busybox flock "$@"; }
fi
umask 077
exec 9>>"$dir/update.lock"
flock -n 9 || exit 1
server() { $service "$@" 9>&-; }

stop() {
	if ! server stop || server status >/dev/null 2>&1; then
		say "could not stop Trove. Leaving the program and database alone"
		exit 1
	fi
}

start() {
	# After an interruption the server may already be accepting writes.
	server status >/dev/null 2>&1 || server start || true
	up
}

fail() { say "$*" >&2; exit 1; }

[ ! -f "$dir/manual-repair" ] || fail "manual repair is pending. Finish setup.sh repair from a verified local bundle"

# An interrupted legacy rollback may have removed the live database.
# Starting Trove would create a new one and hide the loss on the next poll.
require_database() {
	if [ -d "$dir/previous" ] || [ -d "$dir/previous.old" ]; then
		[ -f "$data/trove.db" ] && [ -s "$data/trove.db" ] ||
			fail "missing or empty trove.db. Preserve the previous snapshots and recover the database before updating"
	fi
}

check_legacy_restore() {
	# A complete journaled snapshot can coexist with the legacy set during
	# rotation. Recovery uses the journal and keeps the legacy set separately.
	[ ! -f "$dir/previous/managed" ] || return 0
	for prior in "$dir/previous" "$dir/previous.old"; do
		[ -d "$prior" ] && [ ! -f "$prior/managed" ] &&
			[ ! -f "$prior/legacy-complete" ] || continue
		# The legacy watcher wrote seen after completing the update or rollback.
		# Save the evidence before the next clone can replace that checkout.
		if [ "$prior" = "$dir/previous" ] && [ -s "$dir/seen" ] && [ -d "$dir/repo/.git" ] &&
			completed_head=$(git -C "$dir/repo" rev-parse --verify HEAD 2>/dev/null) &&
			[ "$completed_head" = "$(cat "$dir/seen")" ]; then
			: >"$prior/legacy-complete"
			sync
			continue
		fi
		if { [ -f "$prior/trove.db" ] &&
			! { live_size=$(stat -c %s "$data/trove.db") &&
				prior_size=$(stat -c %s "$prior/trove.db") &&
				[ "$live_size" -ge "$prior_size" ]; }; } ||
			{ { [ -e "$prior/trove.db-wal" ] || [ -e "$data/trove.db-wal" ]; } &&
			cmp -s "$prior/trove.db" "$data/trove.db" &&
			! cmp -s "$prior/trove.db-wal" "$data/trove.db-wal"; }; then
			fail "possible incomplete legacy rollback. Preserve both database sets and reconcile $prior before starting Trove"
		fi
	done
}

# Stage new rollback sets beside the live database so recovery always
# uses the same paths and moves database files by rename.
stage=$data/.trove-restore
legacy_stage=$dir/.trove-restore
if [ -e "$legacy_stage" ] || [ -L "$legacy_stage" ]; then
	if [ -e "$stage" ] || [ -L "$stage" ]; then
		[ "$stage" -ef "$legacy_stage" ] || fail "two restore stages. Preserve both before recovering Trove"
	else
		stage=$legacy_stage
	fi
fi
aside=$bin.rejected

# An older poll could have staged beside the journal. Keep using that
# set, but never let mv copy database files across a mount boundary.
mount_id() {
	awk '$1 == "mnt_id:" { print $2 }' /proc/self/fdinfo/8 8<"$1" 2>/dev/null || true
}

check_restore_mount() {
	[ "$stage" = "$legacy_stage" ] || return 0
	data_mount=$(mount_id "$data")
	[ -n "$data_mount" ] && [ "$data_mount" = "$(mount_id "$dir")" ] ||
		fail "legacy rollback needs the deploy and data directories on the same mount"
}

private() {
	[ -d "$1" ] && [ ! -L "$1" ] &&
		[ "$(stat -c '%u:%a' "$1")" = "$(id -u):700" ] || fail "expected a private directory at $1"
}

room() {
	# Allow a little room for metadata too. The checked copies below are
	# still necessary because the database can grow before Trove stops.
	free=$(df -Pk "$1" | awk 'NR == 2 { print $4 }')
	[ "${free:-0}" -ge "$(($2 / 1024 + 1024))" ] || fail "not enough space for rollback on $1"
}

check_space() {
	bytes=0
	for f in $database; do
		if [ -f "$data/$f" ]; then
			size=$(stat -c %s "$data/$f")
			bytes=$((bytes + size))
		fi
	done
	program=$(stat -c %s "$bin")
	if [ "$(stat -c %d "$data")" = "$(stat -c %d "$dir")" ]; then
		room "$dir" "$((program + bytes * 2))"
	else
		room "$dir" "$((program + bytes))"
		room "$data" "$bytes"
	fi
}

clear_staging() {
	rm -f "$bin.new" "$bin.restore"
	rm -rf "$dir/previous.new"
	if [ -e "$stage" ] || [ -L "$stage" ]; then
		private "$stage"
		for f in $database; do rm -f "$stage/$f"; done
		rmdir "$stage"
	fi
	# Flush the other filesystems before retiring the recovery record.
	sync
}

abandon() {
	if [ -d "$dir/previous.old" ]; then
		# Only the staged snapshot can be here while the original is aside.
		# Keep saving in place until the original is durably back.
		rm -rf "$dir/previous"
		mv -T "$dir/previous.old" "$dir/previous"
	fi
	clear_staging
}

cleanup() {
	# Interrupted between the two snapshot renames.
	if [ -d "$dir/previous.old" ]; then
		if [ ! -d "$dir/previous" ]; then
			mv -T "$dir/previous.old" "$dir/previous"
		elif [ -f "$dir/previous.old/managed" ]; then
			rm -rf "$dir/previous.old"
		else
			# Legacy rollback could have restored only part of this set.
			archive=$(mktemp -d "$dir/legacy.XXXXXX")
			mv -T "$dir/previous.old" "$archive/previous"
			say "kept the legacy snapshot in $archive/previous"
		fi
	fi
	clear_staging
}

# Keep the snapshot independent of the files the restored server will write.
# Stage both before promotion. Rollback then needs no large copies.
prepare() {
	mkdir -m 700 "$dir/previous.new" "$stage"
	cp -p "$bin" "$dir/previous.new/trove"
	for f in $database; do
		[ ! -L "$data/$f" ] || fail "will not follow a link at $data/$f"
		if [ -f "$data/$f" ]; then
			cp -p "$data/$f" "$dir/previous.new/$f"
			cp -p "$dir/previous.new/$f" "$stage/$f"
		elif [ ! -e "$data/$f" ]; then
			: >"$dir/previous.new/$f.absent"
		else
			fail "expected a file at $data/$f"
		fi
	done
	: >"$dir/previous.new/managed"
	if [ -d "$dir/previous" ]; then mv -T "$dir/previous" "$dir/previous.old"; fi
	mv -T "$dir/previous.new" "$dir/previous"
}

verify_database() {
	for f in $database; do
		[ ! -L "$1/$f" ] || fail "will not follow a link at $1/$f"
		if [ -f "$dir/previous/$f.absent" ]; then
			[ ! -e "$1/$f" ] || fail "unexpected $1/$f"
		else
			cmp -s "$dir/previous/$f" "$1/$f" || fail "incomplete restore of $f"
		fi
	done
}

# Even the original OpenRC script cannot start Trove without its executable.
# Take it aside only after a confirmed stop and a complete restore set.
rollback() {
	release=$(cat "$dir/rollback")
	case $release in ''|*[!0-9a-f]*) fail "invalid rollback marker" ;; esac
	private "$stage"
	check_restore_mount
	rejected=${stage%/*}/rejected-$release
	if [ ! -f "$aside" ]; then
		stop
		verify_database "$stage"
		cmp -s "$bin.restore" "$dir/previous/trove" || fail "missing original program"
	fi
	[ -d "$rejected" ] || mkdir -m 700 "$rejected"
	private "$rejected"
	if [ ! -f "$aside" ]; then
		# The destination and rollback record must outlive the executable.
		sync
		mv -T "$bin" "$aside"
	fi
	[ ! -e "$bin" ] || fail "Trove was replaced during rollback"
	# A manual restart might have raced the verification above.
	if server status >/dev/null 2>&1; then stop; fi
	private "$rejected"
	sync
	for f in $database; do
		[ ! -L "$data/$f" ] || fail "will not follow a link at $data/$f"
		[ -e "$data/$f" ] || continue
		[ -f "$data/$f" ] && [ ! -e "$rejected/$f" ] || fail "cannot set aside $f"
		mv -T "$data/$f" "$rejected/$f"
	done
	sync
	mv "$dir/rollback" "$dir/restoring"
}

restore() {
	[ -f "$aside" ] && [ ! -e "$bin" ] || fail "unexpected program during restore"
	private "$stage"
	check_restore_mount
	sync
	for f in $database; do
		[ -f "$stage/$f" ] || continue
		[ ! -e "$data/$f" ] && [ ! -L "$data/$f" ] || fail "unexpected $data/$f during restore"
		mv -T "$stage/$f" "$data/$f"
	done
	verify_database "$data"
	sync
	mv "$dir/restoring" "$dir/restored"
}

# Older instructions use the checkout for manual installation scripts.
reject_checkout() {
	if [ -d "$dir/repo" ]; then mv -T "$dir/repo" "$dir/repo.rejected"; fi
}

# The release id moves with the update. Finish a rollback before any lookup.
# After restoration, retries may start the server but never replay the files.
finish_update() {
	healthy=no
	if [ -f "$dir/pending" ]; then
		# The program has been promoted. Until then retain the previous
		# terminal receipt so an abandoned retry can still be repaired by hand.
		if [ -f "$dir/restored" ]; then mv "$dir/restored" "$dir/seen"; fi
		rm -f "$dir/accepted" "$dir/abandoned"
		sync
		if start; then
			mv "$dir/pending" "$dir/accepted"
			healthy=yes
		else
			say "the new version did not come up: going back"
			mv "$dir/pending" "$dir/rollback"
		fi
	fi
	if [ -f "$dir/accepted" ]; then
		sync
		cleanup
		# A reboot may have stopped an already accepted release. Never
		# roll it back over writes made since its first health check.
		if [ "$healthy" = yes ] || start; then
			mv "$dir/accepted" "$dir/seen"
			if [ "$healthy" = yes ]; then
				say "now running $(cat "$dir/repo/VERSION")"
			else
				say "the installed version is running again"
			fi
			exit 0
		fi
		say "the installed version did not start. Will check for a newer release"
	fi
	if [ -f "$dir/rollback" ]; then
		reject_checkout
		rollback
	fi
	if [ -f "$dir/restoring" ]; then restore; fi
	if [ -f "$dir/restored" ]; then
		if [ ! -e "$bin" ]; then
			sync
			mv -T "$bin.restore" "$bin"
			sync
		fi
		rm -f "$aside"
		cleanup
		if start; then
			mv "$dir/restored" "$dir/seen"
			say "the previous version is running again"
			exit 0
		fi
		say "the restored version did not start. Will check for a newer release"
	fi
}

# Only these two phases may deliberately have the database set aside.
if [ ! -f "$dir/rollback" ] && [ ! -f "$dir/restoring" ]; then
	require_database
	check_legacy_restore
fi
if [ -f "$dir/pending" ] && [ -f "$bin.new" ]; then
	# Interrupted before promotion. The original pair is intact.
	mv "$dir/pending" "$dir/saving"
	sync
fi
if [ -f "$dir/saving" ]; then
	# An older watcher could write this receipt before finding no program.
	if [ ! -e "$bin" ] && [ ! -e "$bin.restore" ] && [ ! -e "$aside" ] &&
		[ ! -e "$bin.new" ] && [ ! -e "$stage" ] && [ ! -L "$stage" ] &&
		[ ! -e "$dir/previous.old" ] && [ ! -e "$dir/previous.new" ]; then
		rm "$dir/saving"
	fi
fi
idle_status=0
if [ -f "$dir/saving" ] && [ -x "$bin" ]; then
	abandon
	# Record that cleanup is durable before attempting to restart. A
	# prior terminal receipt already permits retry and manual repair.
	if [ -f "$dir/accepted" ] || [ -f "$dir/restored" ]; then
		rm "$dir/saving"
	else
		mv "$dir/saving" "$dir/abandoned"
	fi
	sync
fi
finish_update
[ -f "$bin" ] && [ -x "$bin" ] ||
	fail "installed program missing or unusable. Recover from a verified local release bundle"
if [ -f "$dir/abandoned" ]; then
	if start; then
		rm "$dir/abandoned"
		exit 0
	fi
	say "the original version did not start after cleaning up the interrupted save. Will check for a newer release"
	idle_status=1
fi
# A failed recovery can still be repaired by a newer release. If there is
# none, report the failure to the caller and leave the record for retry.
if [ -f "$dir/accepted" ] || [ -f "$dir/restored" ] || [ -f "$dir/saving" ]; then idle_status=1; fi

check_matching() {
	if start; then
		rm -f "$dir/saving" "$dir/restored" "$dir/accepted" "$dir/abandoned"
		mv "$dir/verified" "$dir/seen"
		exit 0
	fi
	say "the installed version did not start. Keeping the previous snapshot"
	idle_status=1
}

if [ -f "$dir/verified" ]; then
	if cmp -s "$dir/repo/trove" "$bin"; then
		check_matching
	else
		rm "$dir/verified"
	fi
fi

export GIT_SSH_COMMAND="ssh -i $dir/key -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$dir/known_hosts -o ConnectTimeout=20"
# GitHub's published host key: https://api.github.com/meta
[ -f "$dir/known_hosts" ] || echo "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl" >"$dir/known_hosts"

rejected_release() {
	[ -e "$data/rejected-$1" ] || [ -e "$dir/rejected-$1" ]
}

unseen() {
	[ -n "$1" ] && [ "$1" != "$(cat "$dir/seen" 2>/dev/null)" ] &&
		[ "$1" != "$(cat "$dir/verified" 2>/dev/null)" ] &&
		[ "$1" != "$(cat "$dir/accepted" 2>/dev/null)" ] &&
		[ "$1" != "$(cat "$dir/restored" 2>/dev/null)" ] && ! rejected_release "$1"
}
head=$(git ls-remote "$remote" refs/heads/release)
unseen "${head%%[!0-9a-f]*}" || exit "$idle_status"
# A fresh copy each time, so old builds do not pile up.
rm -f "$dir/verified"
rm -rf "$dir/repo" "$dir/repo.rejected"
git clone -q --depth 1 --branch release "$remote" "$dir/repo"
# The branch may have moved during the download.
commit=$(git -C "$dir/repo" rev-parse HEAD)
if ! unseen "$commit"; then
	if rejected_release "$commit"; then reject_checkout; fi
	exit "$idle_status"
fi
(cd "$dir/repo" && sha256sum -c SHA256SUMS >/dev/null) || { say "the download is damaged"; exit 1; }
if cmp -s "$dir/repo/trove" "$bin"; then
	# An older updater may have stopped just after replacing the program.
	echo "$commit" >"$dir/verified.new"
	mv "$dir/verified.new" "$dir/verified"
	check_matching
	exit "$idle_status"
fi
version=$(cat "$dir/repo/VERSION")
say "installing $version"

# Exercise both -T options before stopping the installed server.
stage=$data/.trove-restore
[ ! -e "$aside" ] && [ ! -e "$bin.restore" ] && [ ! -e "$stage" ] &&
	[ ! -L "$stage" ] && [ ! -e "$legacy_stage" ] && [ ! -L "$legacy_stage" ] &&
	[ ! -e "$dir/previous.old" ] || fail "unfinished rollback"
command -v sync >/dev/null || fail "need sync"
echo "$commit" >"$dir/saving.new"
mv -T "$dir/saving.new" "$dir/saving" || fail "need mv with -T"
# The receipt must survive even if staging is on another filesystem.
sync
trap abandon EXIT
ln -T "$bin" "$bin.restore" || fail "need ln with -T to keep the original program"
cp "$dir/repo/trove" "$bin.new"
chmod 755 "$bin.new"
check_space
stop
require_database
trap 'abandon; server start >/dev/null 2>&1 || true' EXIT
cmp -s "$bin" "$bin.restore" || fail "installed program changed during staging"
prepare
trap - EXIT
sync
mv "$dir/saving" "$dir/pending"
sync
mv -T "$bin.new" "$bin"
sync
finish_update
exit 1
