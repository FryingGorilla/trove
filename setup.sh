#!/bin/sh
# Run on the server as root (deploy.sh copies it there): installs or updates
# Trove and publishes it to your tailnet, and only there, over HTTPS.
# For OpenRC systems such as postmarketOS and Alpine.
set -eu
cd "$(dirname "$0")"

fail() { echo "setup: $*" >&2; exit 1; }

deploy=/var/lib/trove-deploy
shell_user=trove
home=$(awk -F: -v u=$shell_user '$1 == u { print $6 }' /etc/passwd)
automatic=no
if [ -f "$home/.ssh/trove_deploy" ] || [ -f "$deploy/key" ]; then
	automatic=yes
fi

# Hold the same lock as the watcher through manual replacement and startup.
if [ "$automatic" = yes ] || [ -d "$deploy" ]; then
	if ! command -v flock >/dev/null; then
		busybox --list | grep -qx flock || fail "need flock or the BusyBox flock applet"
		flock() { busybox flock "$@"; }
	fi
	[ -d "$deploy" ] || install -d -m 0700 "$deploy"
	exec 9>>"$deploy/update.lock"
	flock -n 9 || fail "could not lock deployment. Check flock -n or wait for the updater"
fi

# A legacy updater can leave a refused build in the automatic checkout.
if [ . -ef "$deploy/repo.rejected" ] ||
	{ [ . -ef "$deploy/repo" ] && ! cmp -s trove /usr/local/bin/trove; }; then
	fail "the checkout differs from the installed Trove. Use a verified local release bundle"
fi
for phase in saving pending rollback restoring; do
	[ ! -f "$deploy/$phase" ] || fail "let the updater finish recovery first"
done
[ "${1:-}" = repair ] ||
	{ [ ! -f "$deploy/accepted" ] && [ ! -f "$deploy/restored" ] &&
		[ ! -f "$deploy/abandoned" ] && [ ! -f "$deploy/manual-repair" ]; } ||
	fail "let the updater finish recovery, or see README.md for manual repair"
[ ! -e /usr/local/bin/trove.rejected ] || fail "let the updater finish rollback first"
# Even has-account would create a new database.
for prior in "$deploy/previous" "$deploy/previous.old"; do
	[ -d "$prior" ] || continue
	[ -f /var/lib/trove/trove.db ] && [ -s /var/lib/trove/trove.db ] ||
		fail "missing or empty trove.db. Preserve the previous snapshots and recover the database before setup"
	[ ! -f "$deploy/previous/managed" ] && [ ! -f "$prior/managed" ] &&
		[ ! -f "$prior/legacy-complete" ] || continue
	if [ "$prior" = "$deploy/previous" ] && [ -s "$deploy/seen" ] && [ -d "$deploy/repo/.git" ] &&
		revision=$(git -C "$deploy/repo" rev-parse --verify HEAD 2>/dev/null) &&
		[ "$revision" = "$(cat "$deploy/seen")" ]; then
		: >"$prior/legacy-complete"
		sync
		continue
	fi
	if { [ -f "$prior/trove.db" ] &&
		! { live_size=$(stat -c %s "/var/lib/trove/trove.db") &&
			prior_size=$(stat -c %s "$prior/trove.db") &&
			[ "$live_size" -ge "$prior_size" ]; }; } ||
		{ { [ -e "$prior/trove.db-wal" ] || [ -e "/var/lib/trove/trove.db-wal" ]; } &&
		cmp -s "$prior/trove.db" "/var/lib/trove/trove.db" &&
		! cmp -s "$prior/trove.db-wal" "/var/lib/trove/trove.db-wal"; }; then
		fail "possible incomplete legacy rollback. Preserve both database sets and reconcile $prior before setup"
	fi
done

if [ "$automatic" = yes ]; then
	# Check the actual applets before changing a working installation.
	(
		probe=$(mktemp -d /usr/local/bin/.trove-check.XXXXXX)
		trap 'rm -f "$probe/a" "$probe/b"; rmdir "$probe"' EXIT
		: >"$probe/a"
		mv -T "$probe/a" "$probe/b" || fail "need mv with -T"
		ln -T "$probe/b" "$probe/a" || fail "need ln with -T"
		command -v sync >/dev/null || fail "need sync"
	)
fi

if [ "${1:-}" = repair ]; then
	[ -f "$deploy/accepted" ] || [ -f "$deploy/restored" ] ||
		[ -f "$deploy/abandoned" ] || [ -f "$deploy/manual-repair" ] ||
		fail "no completed update recovery needs manual repair"
	bin=/usr/local/bin/trove
	for remaining in "$bin.restore" "$bin.new" "$deploy/previous.new" "$deploy/previous.old" \
		"$deploy/.trove-restore" /var/lib/trove/.trove-restore; do
		[ ! -e "$remaining" ] && [ ! -L "$remaining" ] ||
			fail "let the updater finish cleaning up recovery first"
	done
	[ -x "$bin" ] && [ -s /var/lib/trove/trove.db ] ||
		fail "manual repair needs the installed program and recovered database"

	# Stage before stopping. Keep the receipt until the repaired program is healthy.
	staged=$(mktemp -d /usr/local/bin/.trove-repair.XXXXXX)
	trap 'rm -f "$staged/trove"; rmdir "$staged"' EXIT
	install -m 755 trove "$staged/trove"
	: >"$deploy/manual-repair"
	sync
	if rc-service trove status 9>&- >/dev/null 2>&1; then
		rc-service trove stop 9>&- || fail "could not stop Trove"
	fi
	if rc-service trove status 9>&- >/dev/null 2>&1; then fail "Trove is still running"; fi
	mv -T "$staged/trove" "$bin"
	sync
	rc-service trove start 9>&-
	for _ in 1 2 3 4 5; do
		if rc-service trove status 9>&- >/dev/null 2>&1 &&
			wget -q -T 5 -O /dev/null http://127.0.0.1:8080/; then
			for phase in accepted restored; do
				[ ! -f "$deploy/$phase" ] || mv "$deploy/$phase" "$deploy/seen"
			done
			rm -f "$deploy/abandoned"
			sync
			rm "$deploy/manual-repair"
			echo "Trove passed its health check after repair."
			exit 0
		fi
		sleep 3
	done
	fail "Trove did not become healthy. Kept the recovery receipt and snapshots"
fi

if ! id trove-app >/dev/null 2>&1; then
	addgroup -S trove-app
	adduser -S -D -H -h /var/lib/trove -s /sbin/nologin -G trove-app trove-app
fi
install -d -m 0700 -o trove-app -g trove-app /var/lib/trove
install -m 755 trove /usr/local/bin/trove
install -m 755 trove.initd /etc/init.d/trove
# The terminal tab: a key for Trove, accepted by sshd from this machine only.
apk add -q openssh-client-default openssh-keygen
# Sends the backups off the device, if you set that up under Settings.
apk add -q rclone || echo "rclone was not installed: no offsite backups." >&2
key=/var/lib/trove/ssh/id_ed25519
install -d -m 0700 -o trove-app -g trove-app /var/lib/trove/ssh
[ -f $key ] || su -s /bin/sh trove-app -c "ssh-keygen -q -t ed25519 -N '' -C trove-terminal -f $key"
if [ -n "$home" ]; then
	install -d -m 0700 -o $shell_user "$home/.ssh"
	touch "$home/.ssh/authorized_keys"
	grep -qF "$(cut -d' ' -f2 $key.pub)" "$home/.ssh/authorized_keys" ||
		echo "from=\"127.0.0.1\",no-port-forwarding,no-agent-forwarding $(cat $key.pub)" >>"$home/.ssh/authorized_keys"
	chown $shell_user "$home/.ssh/authorized_keys"
fi

sh ai.sh 9>&- || echo "Claude and Codex were not installed; chat will say so." >&2

as_app() { su -s /bin/sh trove-app -c "exec /usr/local/bin/trove $1 --data /var/lib/trove"; }
if ! as_app has-account 2>/dev/null; then
	echo "Choose the password for Trove (8 characters or more)."
	stty -echo
	printf "Password: "
	read -r password
	printf "\nAgain: "
	read -r again
	stty echo
	echo
	[ "$password" = "$again" ] || { echo "They differ; run setup again." >&2; exit 1; }
	printf '%s\n' "$password" | as_app passwd
fi

rc-update add trove default || true
rc-service trove restart 9>&-
sleep 3
rc-service trove status 9>&-
wget -qO /dev/null http://127.0.0.1:8080/

tailscale serve --bg 8080 9>&-
tailscale serve status
# New builds from GitHub install themselves, if this server has the
# repository's deploy key.
if [ "$automatic" = yes ]; then
	apk add -q git openssh-client-default
	[ ! -f "$home/.ssh/trove_deploy" ] || install -m 600 "$home/.ssh/trove_deploy" /var/lib/trove-deploy/key
	# postmarketOS has no /usr/local/sbin until something makes it.
	install -d /usr/local/sbin
	[ -f /usr/local/sbin/trove-update ] || install -m 755 update.sh /usr/local/sbin/trove-update
	[ -f /etc/init.d/trove-update ] || install -m 755 trove-update.initd /etc/init.d/trove-update
	# This run installed the program from here, which may be older than the newest
	# build: have the updater look again.
	rm -f /var/lib/trove-deploy/seen
	rc-update add trove-update default || true
	rc-service trove-update restart 9>&-
	echo "New versions pushed to GitHub install themselves (log: /var/log/trove-update.log)."
fi

echo "Trove is installed."
echo "Sign Claude and Codex in under Settings."
echo "Password manager: sudo sh trove-app/vaultwarden.sh"
