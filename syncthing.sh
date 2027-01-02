#!/bin/sh
# Optional. On the server, as root: keeps Trove's files folder in step with your
# other devices through Syncthing, which also works when they are apart from the
# server for a while. It uses about 60 MB of memory.
#
#   sudo sh syncthing.sh                    installs it and shows this server's ID
#   sudo sh syncthing.sh DEVICE-ID [NAME]   shares the folder with another device
#
# On the other device: install Syncthing (Android: Syncthing-Fork), add this
# server's ID, and accept the folder "Trove files".
set -eu

# Overridden to try the script without touching a system.
home=${SYNC_HOME:-/var/lib/trove/syncthing}
files=${SYNC_FILES:-/var/lib/trove/files}
user=${SYNC_USER-trove-app}

# Runs syncthing as the server's user, or as you when trying it out.
st() {
	if [ -n "$user" ]; then
		su -s /bin/sh "$user" -c 'exec syncthing "$@"' syncthing "$@"
	else
		syncthing "$@"
	fi
}
cli() { st cli --home="$home" "$@"; }

if [ -z "${SYNC_HOME:-}" ]; then
	[ "$(id -u)" = 0 ] || { echo "run this as root" >&2; exit 1; }
	id "$user" >/dev/null 2>&1 || { echo "install Trove first (setup.sh)" >&2; exit 1; }
	command -v syncthing >/dev/null || apk add -q syncthing
	install -d -m 0700 -o "$user" -g "$user" "$home" "$files"
	[ -f "$home/config.xml" ] || st generate --home="$home" --no-port-probing >/dev/null
	cat >/etc/init.d/trove-sync <<EOF
#!/sbin/openrc-run
description="Syncthing for Trove's files"
supervisor=supervise-daemon
command=/usr/bin/syncthing
command_args="serve --no-browser --home=$home --gui-address=127.0.0.1:8384"
command_user="$user:$user"
output_log=/var/log/trove-sync.log
error_log=/var/log/trove-sync.log
respawn_delay=10
umask=077

depend() {
	need net
}

start_pre() {
	checkpath -f -o $user:$user -m 0600 /var/log/trove-sync.log
}
EOF
	chmod 755 /etc/init.d/trove-sync
	rc-update add trove-sync default
	rc-service trove-sync start
fi

# The command line talks to the running program, which takes a moment to start.
tries=0
until cli show system >/dev/null 2>&1; do
	tries=$((tries + 1))
	[ $tries -lt 60 ] || { echo "Syncthing did not start; see /var/log/trove-sync.log" >&2; exit 1; }
	sleep 2
done

if ! cli config folders list | grep -qx trove-files; then
	cli config folders add --id trove-files --label "Trove files" --path "$files"
	# What another device deletes or overwrites is kept for 30 days.
	cli config folders trove-files versioning type set trashcan
	cli config folders trove-files versioning params set cleanoutDays 30
fi

if [ $# -gt 0 ]; then
	cli config devices list | grep -qx "$1" || cli config devices add --device-id "$1" --name "${2:-device}"
	cli config folders trove-files devices add --device-id "$1" 2>/dev/null || true
	echo "Shared with $1."
else
	echo "This server's ID:"
	st device-id --home="$home"
	echo "Then run here: sudo sh trove-app/syncthing.sh THE-OTHER-DEVICE'S-ID"
fi
