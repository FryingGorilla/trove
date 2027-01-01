#!/bin/sh
# Run on the server as root: installs or updates Vaultwarden and publishes it
# to your tailnet on port 8443. Run it again after creating your account, to
# close sign-ups. A vault uploaded in Trove is moved in first.
set -eu
apk add -q vaultwarden vaultwarden-openrc vaultwarden-web-vault sqlite argon2

host=$(tailscale status --json | sed -n 's/.*"DNSName": "\([^"]*\)\.",.*/\1/p' | head -n 1)
[ -n "$host" ] || { echo "Tailscale is not connected." >&2; exit 1; }
db=/var/lib/vaultwarden/db.sqlite3
data=/var/lib/vaultwarden
upload=/var/lib/trove/vaultwarden-import
old=
# Until it first starts the folder is root's, and so would be what is moved in.
[ "$(stat -c %U $data)" != root ] || chown vaultwarden:vaultwarden $data

# A vault uploaded in Trove. Its files are unpacked and copied by the
# unprivileged user that owns the data: nothing in them is trusted as root.
if [ -f $upload ]; then
	user=$(stat -c %U $data)
	as_vault() { su -s /bin/sh "$user" -c "umask 077; $1"; }
	work=$(mktemp -d /var/tmp/vaultwarden-import.XXXXXX)
	trap 'rm -rf "$work"' EXIT
	su -s /bin/sh trove-app -c "cat $upload" >"$work/file"
	mkdir "$work/files"
	chown -R "$user" "$work"
	case $(head -c 15 "$work/file" | tr -d '\0') in
	"SQLite format 3") as_vault "cp $work/file $work/files/db.sqlite3" ;;
	PK*) as_vault "unzip -q $work/file -d $work/files" ;;
	*) as_vault "cd $work/files && { tar -xzf ../file 2>/dev/null || tar -xf ../file; }" ;;
	esac
	found=$(find "$work/files" -type f -name db.sqlite3 | head -n 1)
	[ -n "$found" ] || { echo "The upload has no db.sqlite3 in it." >&2; exit 1; }
	new=$(dirname "$found")
	case $new in *[!A-Za-z0-9/._-]*) echo "The folder names in the upload have unusual characters." >&2; exit 1 ;; esac
	[ "$(as_vault "sqlite3 $found 'pragma integrity_check'")" = ok ] || { echo "Its database is damaged." >&2; exit 1; }
	count=$(as_vault "sqlite3 $found 'select count(*) from users'")
	echo "The uploaded vault has $count account(s)."
	if [ -f $db ] && [ "$(sqlite3 $db 'select count(*) from users')" -gt 0 ]; then
		printf 'It REPLACES the vault on this server (a copy is kept). Continue? [y/N] '
		read -r answer
		[ "$answer" = y ] || [ "$answer" = Y ] || { echo "Nothing changed."; exit 0; }
	fi
	rc-service vaultwarden stop >/dev/null 2>&1 || true
	old=$data/before-import-$(date +%Y%m%d-%H%M%S)
	as_vault "mkdir $old && cd $data && for f in db.sqlite3* attachments sends rsa_key*; do [ ! -e \$f ] || mv \$f $old/; done"
	# config.json stays behind: it would override this server's address and keys.
	as_vault "cd $new && for f in db.sqlite3* attachments sends rsa_key*; do [ ! -e \$f ] || cp -R \$f $data/; done"
fi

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
	# The folder above it, made by that line, would let only root through.
	chmod a+x /var/backups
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
if [ -n "$old" ]; then
	n=0
	until wget -q -T 3 -O /dev/null http://127.0.0.1:8222/alive 2>/dev/null; do
		n=$((n + 1))
		if [ $n -ge 30 ]; then
			echo "The imported vault does not start: putting the old one back." >&2
			echo "(Is this server's Vaultwarden older than the one it came from?)" >&2
			rc-service vaultwarden stop >/dev/null 2>&1 || true
			as_vault "cd $data && rm -rf db.sqlite3* attachments sends rsa_key* && for f in $old/*; do [ ! -e \$f ] || mv \$f .; done"
			rc-service vaultwarden start
			exit 1
		fi
		sleep 2
	done
	rm -f $upload
	echo "Imported. What was here before is in $old."
fi
tailscale serve --bg --https=8443 8222
if $signups; then
	echo "Now create your account at https://$host:8443, then run this again."
else
	echo "Vaultwarden is at https://$host:8443. Sign-ups are closed."
fi
