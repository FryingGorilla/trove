#!/bin/sh
# Run on the server as root: installs or updates Vaultwarden and publishes it
# to your tailnet on port 8443. Run it again after creating your account, to
# close sign-ups.
set -eu
apk add -q vaultwarden vaultwarden-openrc vaultwarden-web-vault sqlite argon2

host=$(tailscale status --json | sed -n 's/.*"DNSName": "\([^"]*\)\.",.*/\1/p' | head -n 1)
[ -n "$host" ] || { echo "Tailscale is not connected." >&2; exit 1; }
db=/var/lib/vaultwarden/db.sqlite3
signups=true
if [ -f $db ] && [ "$(sqlite3 $db 'select count(*) from users')" -gt 0 ]; then
	signups=false
fi

conf=/etc/conf.d/vaultwarden
# The key to Vaultwarden's own settings page (/admin). It keeps only a hash;
# Trove gets the key, to show it to you when you are signed in.
info=/var/lib/trove/vaultwarden.json
token=$(sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p' $info 2>/dev/null || true)
[ -n "$token" ] || token=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
hashed=$(printf %s "$token" | argon2 "$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')" -id -e -k 19456 -t 2 -p 1)
if id trove-app >/dev/null 2>&1; then
	printf '{"url":"https://%s:8443","token":"%s"}\n' "$host" "$token" >$info
	chown trove-app:trove-app $info
	chmod 600 $info
fi
sed -i '/^# trove-begin$/,/^# trove-end$/d' $conf
cat >>$conf <<EOF
# trove-begin
export ROCKET_ADDRESS=127.0.0.1
export ROCKET_PORT=8222
# One user: the defaults are sized for many.
export ROCKET_WORKERS=2
export DATABASE_MAX_CONNS=2
export WEB_VAULT_ENABLED=true
export DOMAIN=https://$host:8443
export SIGNUPS_ALLOWED=$signups
export INVITATIONS_ALLOWED=false
export ADMIN_TOKEN='$hashed'
# trove-end
EOF

cat >/etc/periodic/daily/vaultwarden-backup <<'EOF'
#!/bin/sh
# Two weeks of copies. On the same disk: they do not survive losing the device.
set -eu
umask 077
cd /var/lib/vaultwarden
[ -f db.sqlite3 ] || exit 0
mkdir -p backups
out=backups/$(date +%F)
mkdir -p "$out"
sqlite3 db.sqlite3 ".backup $out/db.sqlite3"
for f in attachments sends rsa_key*; do
	[ ! -e "$f" ] || cp -a "$f" "$out/"
done
ls -d backups/* | head -n -14 | xargs -r rm -rf
# The newest copy where Trove can read it, to send it off the device with the
# rest. The vault in it is encrypted with your master password.
if id trove-app >/dev/null 2>&1; then
	install -d -m 0750 -g trove-app /var/backups/vaultwarden
	rm -rf /var/backups/vaultwarden/*
	cp -a "$out" /var/backups/vaultwarden/
	chgrp -R trove-app /var/backups/vaultwarden
	chmod -R g+rX /var/backups/vaultwarden
fi
EOF
chmod 755 /etc/periodic/daily/vaultwarden-backup

/etc/periodic/daily/vaultwarden-backup
rc-update add crond default >/dev/null 2>&1 || true
rc-service crond start >/dev/null 2>&1 || true
rc-update add vaultwarden default >/dev/null 2>&1 || true
rc-service vaultwarden restart
tailscale serve --bg --https=8443 8222
if $signups; then
	echo "Now create your account at https://$host:8443, then run this again."
else
	echo "Vaultwarden is at https://$host:8443. Sign-ups are closed."
fi
