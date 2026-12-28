#!/bin/sh
# Run on the server as root (deploy.sh copies it there): installs or updates
# Trove and publishes it to your tailnet, and only there, over HTTPS.
# For OpenRC systems such as postmarketOS and Alpine.
set -eu
cd "$(dirname "$0")"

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
shell_user=trove
home=$(awk -F: -v u=$shell_user '$1 == u { print $6 }' /etc/passwd)
if [ -n "$home" ]; then
	install -d -m 0700 -o $shell_user "$home/.ssh"
	touch "$home/.ssh/authorized_keys"
	grep -qF "$(cut -d' ' -f2 $key.pub)" "$home/.ssh/authorized_keys" ||
		echo "from=\"127.0.0.1\",no-port-forwarding,no-agent-forwarding $(cat $key.pub)" >>"$home/.ssh/authorized_keys"
	chown $shell_user "$home/.ssh/authorized_keys"
fi

sh ai.sh || echo "Claude and Codex were not installed; chat will say so." >&2
# Written by pair.sh on the PC: where the local models are.
# Used once, so that running setup again keeps what you changed in Settings.
if [ -f ../trove-ai.json ]; then
	install -m 600 -o trove-app -g trove-app ../trove-ai.json /var/lib/trove/ai.json
	rm ../trove-ai.json
fi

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
rc-service trove restart
sleep 3
rc-service trove status
wget -qO /dev/null http://127.0.0.1:8080/

tailscale serve --bg 8080
tailscale serve status
# New builds from GitHub install themselves, if this server has the
# repository's deploy key.
if [ -f "$home/.ssh/trove_deploy" ] || [ -f /var/lib/trove-deploy/key ]; then
	apk add -q git openssh-client-default
	install -d -m 0700 /var/lib/trove-deploy
	[ ! -f "$home/.ssh/trove_deploy" ] || install -m 600 "$home/.ssh/trove_deploy" /var/lib/trove-deploy/key
	# postmarketOS has no /usr/local/sbin until something makes it.
	install -d /usr/local/sbin
	install -m 755 update.sh /usr/local/sbin/trove-update
	install -m 755 trove-update.initd /etc/init.d/trove-update
	# This run installed the program from here, which may be older than the newest
	# build: have the updater look again.
	rm -f /var/lib/trove-deploy/seen
	rc-update add trove-update default || true
	rc-service trove-update restart
	echo "New versions pushed to GitHub install themselves (log: /var/log/trove-update.log)."
fi

echo "Trove is installed."
echo "Sign Claude and Codex in under Settings."
echo "Password manager: sudo sh trove-app/vaultwarden.sh"
