#!/bin/sh
# Messaging bridges for Trove's inbox, on the server: tuwunel, a small Matrix
# server that only listens to this machine, and the mautrix bridges that bring
# your chats into it. Trove reads them there and never sends anything.
#
#   sudo sh trove-app/bridges.sh                  # Discord
#   sudo sh trove-app/bridges.sh discord telegram # others too: telegram, meta
#
# Sign in to each in Trove, under Inbox. Run it again after a change.
set -eu

dir=${BRIDGES_DIR:-/var/lib/trove-bridges}
data=${TROVE_DATA:-/var/lib/trove}
owner=${TROVE_USER:-trove-app}
user=${BRIDGES_USER:-trove-bridges}
# Set to try it without root: nothing is installed and no services are made.
test=${BRIDGES_TEST:-}
nets=${*:-discord}
server=http://127.0.0.1:6167
domain=trove.local
me="@me:$domain"

say() { echo "bridges: $*"; }
fail() { say "$*" >&2; exit 1; }

port() { case $1 in telegram) echo 29317 ;; meta) echo 29319 ;; discord) echo 29334 ;; esac; }
title() { case $1 in telegram) echo Telegram ;; meta) echo Messenger ;; discord) echo Discord ;; esac; }
program() {
	case $1 in
	tuwunel) echo "${TUWUNEL:-tuwunel}" ;;
	telegram) echo "${MAUTRIX_TELEGRAM:-mautrix-telegram}" ;;
	meta) echo "${MAUTRIX_META:-mautrix-meta}" ;;
	discord) echo "${MAUTRIX_DISCORD:-mautrix-discord}" ;;
	esac
}
for net in $nets; do
	[ -n "$(port "$net")" ] || fail "there is no bridge called $net: telegram, meta or discord"
done

if [ -z "$test" ]; then
	[ "$(id -u)" = 0 ] || fail "run it with sudo"
	[ -d "$data" ] || fail "set Trove up first: sudo sh trove-app/setup.sh"
	packages="tuwunel curl"
	for net in $nets; do packages="$packages mautrix-$net"; done
	# shellcheck disable=SC2086 # a list of names
	apk add $packages
	if ! id "$user" >/dev/null 2>&1; then
		addgroup -S "$user"
		adduser -S -D -H -h "$dir" -s /sbin/nologin -G "$user" "$user"
	fi
fi

umask 077
mkdir -p "$dir/server" "$dir/appservices" "$dir/secrets" "$dir/logs"
# Made once, then kept: the bridges and Trove know each other by these.
secret() {
	[ -s "$dir/secrets/$1" ] || head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' >"$dir/secrets/$1"
	cat "$dir/secrets/$1"
}
token=$(secret token)

# No federation and no sign-ups: the only accounts are made by the appservices.
cat >"$dir/tuwunel.toml" <<EOF
[global]
server_name = "$domain"
database_path = "$dir/server"
address = ["127.0.0.1"]
port = 6167
appservice_dir = "$dir/appservices"
allow_federation = false
allow_registration = false
log = "warn"
# A phone, not a data centre: by default it starts a thousand threads.
db_pool_affinity = false
db_pool_workers = 4
db_pool_workers_limit = 4
db_pool_max_workers = 16
stream_width_default = 8
cache_capacity_modifier = 0.3
db_cache_capacity_mb = 32
db_write_buffer_capacity_mb = 16
EOF

# This token may act as you on this private server, and nowhere else. Trove reads
# with it, and the bridges use it so your own messages show as yours.
cat >"$dir/appservices/doublepuppet.yaml" <<EOF
id: doublepuppet
url: null
as_token: $token
hs_token: $(secret unused)
sender_localpart: doublepuppet
rate_limited: false
namespaces:
  users:
    - regex: '@.*:trove\.local'
      exclusive: false
EOF

# Telegram wants every program that signs in to have its own keys.
telegram_keys() {
	[ -s "$dir/secrets/telegram" ] && return 0
	id=${TELEGRAM_API_ID:-}
	hash=${TELEGRAM_API_HASH:-}
	if [ -z "$id" ] && [ -t 0 ]; then
		echo "Telegram needs keys of your own: at https://my.telegram.org open"
		echo "“API development tools”, make an app, and copy the two values here."
		echo "(Empty skips Telegram for now.)"
		printf 'api_id: ' && read -r id
		[ -z "$id" ] || { printf 'api_hash: ' && read -r hash; }
	fi
	case $id in '' | *[!0-9]*) return 1 ;; esac
	case $hash in '' | *[!0-9a-f]*) return 1 ;; esac
	echo "$id $hash" >"$dir/secrets/telegram"
}

common() { # net bot
	cat <<EOF
homeserver:
  address: $server
  domain: $domain
appservice:
  address: http://127.0.0.1:$(port "$1")
  hostname: 127.0.0.1
  port: $(port "$1")
  id: $1
  bot:
    username: $2
EOF
}

# Only what differs from a bridge's own defaults: it fills in the rest.
configure() {
	net=$1
	case $net in
	telegram)
		read -r id hash <"$dir/secrets/telegram"
		common telegram telegrambot
		cat <<EOF
  username_template: telegram_{{.}}
network:
  api_id: $id
  api_hash: $hash
  sync:
    create_limit: 40
    login_sync_limit: 40
EOF
		;;
	meta)
		common meta metabot
		cat <<EOF
  username_template: meta_{{.}}
EOF
		;;
	discord)
		common discord discordbot
		cat <<EOF
  database:
    type: sqlite3-fk-wal
    uri: file:$dir/discord/bridge.db?_txlock=immediate
bridge:
  username_template: discord_{{.}}
  permissions:
    "$me": admin
  provisioning:
    shared_secret: $(secret provision-discord)
  login_shared_secret_map:
    $domain: as_token:$token
  backfill:
    forward_limits:
      initial:
        dm: 200
        channel: 200
        thread: 0
      missed:
        dm: 1000
        channel: 1000
        thread: 0
  encryption:
    allow: false
logging:
  min_level: warn
EOF
		return
		;;
	esac
	cat <<EOF
database:
  type: sqlite3-fk-wal
  uri: file:$dir/$net/bridge.db?_txlock=immediate
bridge:
  permissions:
    "$me": admin
provisioning:
  shared_secret: $(secret "provision-$net")
double_puppet:
  secrets:
    $domain: as_token:$token
backfill:
  enabled: true
  max_initial_messages: 200
encryption:
  allow: false
logging:
  min_level: warn
EOF
}

made=
for net in $nets; do
	if [ "$net" = telegram ] && ! telegram_keys; then
		say "Telegram skipped: no keys given"
		continue
	fi
	mkdir -p "$dir/$net"
	if [ ! -s "$dir/appservices/$net.yaml" ]; then
		configure "$net" >"$dir/$net/config.yaml"
		# Writes the registration, and its tokens into the config.
		(cd "$dir/$net" && "$(program "$net")" -g -c config.yaml -r "$dir/appservices/$net.yaml" >/dev/null) ||
			fail "$(title "$net") would not take its configuration"
		made="$made $net"
	fi
done

# Every bridge ever set up keeps running, not only the ones named this time.
all=
for net in telegram meta discord; do
	[ ! -s "$dir/appservices/$net.yaml" ] || all="$all $net"
done

stop_test() {
	for file in "$dir"/logs/*.pid; do
		[ ! -f "$file" ] || kill "$(cat "$file")" 2>/dev/null || true
		rm -f "$file"
	done
}

start() { # name directory command...
	name=$1 where=$2
	shift 2
	if [ -n "$test" ]; then
		(cd "$where" && exec "$@" >"$dir/logs/$name.log" 2>&1) &
		echo $! >"$dir/logs/$name.pid"
		return
	fi
	command=$(command -v "$1") || fail "$1 is not installed"
	shift
	needs=localmount
	[ "$name" = trove-matrix ] || needs="localmount trove-matrix"
	cat >"/etc/init.d/$name" <<EOF
#!/sbin/openrc-run
name="$name"
supervisor=supervise-daemon
command="$command"
command_args="$*"
command_user="$user:$user"
directory="$where"
output_log="$dir/logs/$name.log"
error_log="$dir/logs/$name.log"
# Return memory to the phone rather than keeping it for later.
export GOMEMLIMIT=96MiB
respawn_delay=10
respawn_max=0

depend() {
	need $needs
	after net
}
EOF
	chmod 755 "/etc/init.d/$name"
	rc-update add "$name" default >/dev/null || true
	rc-service "$name" restart
}

if [ -n "$test" ]; then stop_test; else chown -R "$user:$user" "$dir"; fi

start trove-matrix "$dir" "$(program tuwunel)" -c "$dir/tuwunel.toml"
say "waiting for the server"
tries=0
until curl -fs -m 3 "$server/_matrix/client/versions" >/dev/null 2>&1; do
	tries=$((tries + 1))
	[ $tries -lt 60 ] || fail "the server did not start: see $dir/logs/trove-matrix.log"
	sleep 1
done

# Your account on it. Saying again that it exists is fine.
answer=$(curl -s -m 20 -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
	-d '{"type":"m.login.application_service","username":"me","inhibit_login":true}' \
	"$server/_matrix/client/v3/register")
case $answer in
*user_id* | *M_USER_IN_USE*) ;;
*) fail "could not make the account: $answer" ;;
esac

for net in $all; do
	start "trove-bridge-$net" "$dir/$net" "$(program "$net")" -c "$dir/$net/config.yaml"
done

# What Trove needs to read the chats and to sign you in.
{
	printf '{"homeserver":"%s","user":"%s","token":"%s","bridges":[' "$server" "$me" "$token"
	comma=
	for net in $all; do
		api=v3
		[ "$net" != discord ] || api=discord
		printf '%s{"id":"%s","name":"%s","api":"%s","url":"http://127.0.0.1:%s","secret":"%s"}' \
			"$comma" "$net" "$(title "$net")" "$api" "$(port "$net")" "$(secret "provision-$net")"
		comma=,
	done
	printf ']}\n'
} >"$data/bridges.json.new"
[ -n "$test" ] || chown "$owner:$owner" "$data/bridges.json.new"
mv "$data/bridges.json.new" "$data/bridges.json"

say "ready:${all:- no bridge yet}. Sign in under Inbox in Trove."
[ -z "$made" ] || say "set up:$made"
