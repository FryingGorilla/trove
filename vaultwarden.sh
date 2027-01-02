#!/bin/sh
# Run on the server as root: installs or updates Vaultwarden and publishes it
# to your tailnet on port 8443. After creating your account run it again and
# verify sign-ups in settings. After upgrading Trove, run Update or reconfigure to
# install the guarded daily copy. Only Import it passes an upload identity.
# trove-vault-2
set -eu
data=/var/lib/vaultwarden
trove=/var/lib/trove
upload=$trove/vaultwarden-import
info=$trove/vaultwarden.json
conf=/etc/conf.d/vaultwarden
backup=/etc/periodic/daily/vaultwarden-backup
recovery=/etc/conf.d/.vaultwarden-import
store=/var/lib/trove-vault-backup
pending=$store/.vaultwarden-pending
copies=$store/vaultwarden
retired=/etc/periodic/.vaultwarden-retired
first=/etc/conf.d/.vaultwarden-first

fail() { echo "$*" >&2; exit 1; }
recovery_help() {
	echo "Check $data and $recovery/paths. Restore the boot settings listed in $recovery/runlevels only after the vault is healthy." >&2
	echo "Keep $upload, the backups and the previous settings in $recovery/conf and $recovery/info if present." >&2
	echo "Finish recovery before removing $recovery and running setup again." >&2
}

# Only uploads and other setups wait for the operator. Daily copies use
# a separate lock on the live data, held only after confirmation.
lock=$trove
[ -d "$lock" ] || lock=/var/lib
exec 9<"$lock"
flock -n 9 || fail "Another setup or upload is in progress."
if [ -d "$recovery" ]; then
	recovery_help
	fail "An earlier setup did not finish."
fi
# Use the same identity as Trove, including for files from older versions.
# Unlike ctime, mtime stays the same when we pin the upload with a hard link.
check_upload() {
	[ -f "$1" ] && [ ! -L "$1" ] || fail "No waiting upload. Refresh the vault page."
	stamp=$(stat -c '%i-%s-%Y %y' "$1")
	ns=${stamp#*.}
	[ "$2" = "${stamp%% *}-${ns%% *}" ] || fail "The upload changed. Refresh the vault page and check the file before importing."
}
case "$#:${1:-}" in
2:--import) check_upload "$upload" "$2" ;;
1:--configure) ;;
0:) [ ! -e "$upload" ] || fail "A vault is waiting. Use Import it in the updated Trove to select that upload." ;;
*) fail "Run setup from the Password manager page in Trove." ;;
esac
service() { rc-service vaultwarden "$1" 7<&- 8<&- 9<&-; }
umask 077

as_user() {
	owner=$1
	shift
	# shellcheck disable=SC2016 # Expanded only by the unprivileged shell.
	su -s /bin/sh "$owner" -c 'umask 077; exec "$@"' -- sh "$@" 7<&- 8<&- 9<&-
}
as_vault() { as_user "$user" "$@"; }
as_app() { as_user trove-app "$@"; }

# Move only the vault contents. Leave this server's config.json, backups
# and any earlier imports alone. Both directories are on the same disk.
transfer_vault() {
	as_vault sh -eu -s -- "$1" "$2" "$3" <<-'SH'
		cd "$1"
		for f in db.sqlite3* attachments sends rsa_key*; do
			[ -e "$f" ] || [ -L "$f" ] || continue
			[ ! -e "$2/$f" ] && [ ! -L "$2/$f" ] || exit 1
			if [ "$3" = copy ]; then cp -a "$f" "$2/"; else mv "$f" "$2/"; fi
		done
	SH
}
move_vault() { transfer_vault "$1" "$2" move; }

probe() {
	service status >/dev/null 2>&1 && [ -s "$data/db.sqlite3" ] || return 1
	alive=$(wget -q -T 3 -O - http://127.0.0.1:8222/alive) || return 1
	# Accept the vault clock or a version number, never a placeholder page.
	case ${alive#\"} in ????-??-??T??:??:??*) return 0 ;; esac
	version=$(wget -q -T 3 -O - http://127.0.0.1:8222/api/version) || return 1
	case ${version#\"} in [0-9]*.[0-9]*|v[0-9]*.[0-9]*) return 0 ;; *) return 1 ;; esac
}

account_count() {
	as_vault sqlite3 -readonly -cmd '.timeout 1000' "$data/db.sqlite3" 'select count(*) from users'
}

healthy() {
	tries=0
	good=0
	while [ "$tries" -lt 30 ]; do
		if probe; then
			good=$((good + 1))
			if [ "$good" -eq 2 ]; then
				if observed=$(account_count); then
					case $observed in ''|*[!0-9]*) return 1 ;; esac
					if [ "$observed" -lt "$1" ]; then
						echo "Expected at least $1 accounts but found $observed after startup. Check the saved copies." >&2
						return 1
					fi
					return 0
				fi
				good=0
			fi
		else
			good=0
		fi
		tries=$((tries + 1))
		sleep 2 || return 1
	done
	return 1
}

# OpenRC must never start from half a vault, even after a power cut.
# Record all enabled runlevels before removing the first one.
suspend_boot() {
	for link in /etc/runlevels/*/vaultwarden; do
		[ -L "$link" ] || continue
		level=${link%/*}
		echo "${level##*/}" >>"$recovery/runlevels"
	done
	while read -r level; do
		rc-update del vaultwarden "$level"
		[ ! -L "/etc/runlevels/$level/vaultwarden" ] || fail "Could not suspend automatic startup."
	done <"$recovery/runlevels"
}
restore_boot() {
	while read -r level; do
		[ -L "/etc/runlevels/$level/vaultwarden" ] || rc-update add vaultwarden "$level" || return 1
		[ -L "/etc/runlevels/$level/vaultwarden" ] || return 1
	done <"$recovery/runlevels"
}

work=
stage=
hold=
old=
phase=
new_pending=false
saved=
keep_source=false
before=
keep_before=false
updating_info=false
rollback() {
	# Only after every original was saved can anything in the live slots be new.
	if [ "$phase" = starting ]; then
		service stop || { echo "Could not stop Vaultwarden for recovery." >&2; return 1; }
	fi
	if [ -n "$old" ]; then
		if [ "$phase" = installing ] || [ "$phase" = starting ]; then
			move_vault "$data" "$stage" || return 1
		fi
		echo "Restoring originals from $old to $data." >>"$recovery/paths" || echo "Check both original locations." >&2
		move_vault "$old" "$data" || return 1
	fi
	cp -p "$recovery/conf" "$next" && mv "$next" "$conf" || return 1
	if $updating_info; then
		if [ -f "$recovery/info" ]; then
			as_app cmp -s - "$info" <"$recovery/info" || store_info <"$recovery/info" || return 1
		else
			as_app rm -f "$info" || return 1
		fi
	fi
	if $previous; then
		minimum=$count
		if [ -n "$old" ]; then
			# Even a failed fallback can migrate the previous vault. Keep an
			# independent, complete set, also after a partial move back.
			transfer_vault "$data" "$old" copy || return 1
			echo "Previous files preserved in $old before recovery startup." >&2
			old=
			minimum=$(account_count) || return 1
		fi
		if [ -n "$before" ] && [ "$phase" = starting ]; then
			# Retrying the installed binary could run migrations again. Keep
			# both versions, including any writes accepted during startup.
			failed=$(as_vault mktemp -d "$data/failed-update-XXXXXX") || return 1
			echo "Files after the failed restart: $failed" >>"$recovery/paths" || return 1
			transfer_vault "$data" "$failed" copy || return 1
			echo "Failed restart files kept in $failed." >&2
			[ -s "$data/db.sqlite3" ] || { echo "No database to restart. Keep $before." >&2; return 1; }
		fi
		if ! service start || ! healthy "$minimum"; then
			echo "The previous settings are back, but Vaultwarden did not come up." >&2
			return 1
		fi
		if [ -n "$before" ]; then
			echo "The previous settings were restored. Vaultwarden is responding with the current files. Database changes may remain." >&2
		else
			echo "The previous vault was restored and is responding." >&2
		fi
	else
		# Only a first attempt that started with no vault can leave
		# fragments we can safely put aside for a fresh retry.
		if [ "$phase" = starting ] && [ -z "$old" ] && [ ! -s "$data/db.sqlite3" ] &&
			[ -f "$first" ] && [ "$(cat "$first")" = empty ]; then
			fragments=$(as_vault mktemp -d "$data/failed-setup-XXXXXX") || return 1
			echo "First startup files: $fragments" >>"$recovery/paths" || return 1
			move_vault "$data" "$fragments" || return 1
			if [ -f "$data/config.json" ]; then as_vault mv "$data/config.json" "$fragments/" || return 1; fi
			echo "First startup files kept in $fragments. Retry setup." >&2
		fi
		echo "The original settings were restored. There was no previous database." >&2
	fi
}
finish() {
	trap - EXIT
	trap '' HUP INT TERM
	if [ -n "$before" ]; then
		if $keep_before; then
			echo "Private copy from before the restart kept in $before." >&2
		else
			as_vault rm -rf "$before"
		fi
	fi
	if [ -n "$phase" ]; then
		if [ "$phase" = ready ]; then
			echo "The vault started but setup did not finish." >&2
			recovery_help
			exit 1
		fi
		if [ "$phase" != preparing ]; then
			echo "Setup failed while $phase. Starting recovery." >&2
			if ! rollback; then
				echo "Could not confirm recovery. Setup and daily copies are paused." >&2
				recovery_help
				exit 1
			fi
			# The service may already have accepted writes missing from the upload.
			if [ "$phase" = starting ] && [ -n "$stage" ]; then
				echo "Keep the failed vault in $stage and check it for later changes." >&2
				stage=
			fi
		fi
		if [ -n "$saved" ] && [ -d "$saved/export" ]; then
			mv -T "$saved/export" "$copies" || { recovery_help; exit 1; }
			rmdir "$saved"
		fi
		restore_boot || { recovery_help; exit 1; }
		if $new_pending; then rm -f "$pending"; fi
		rm -rf "$recovery"
		[ -z "$old" ] || as_vault rmdir "$old"
	fi
	if [ -n "$hold" ]; then
		if $keep_source && [ -f "$hold/source" ] && [ ! "$upload" -ef "$hold/source" ]; then
			echo "Keep the original upload in $hold/source until you verify a complete backup." >&2
		else
			as_app rm -f "$hold/source"
			as_app rmdir "$hold"
		fi
	fi
	[ -z "$stage" ] || as_vault rm -rf "$stage"
	[ -z "$work" ] || rm -rf "$work"
	rm -f "$next" "$daily"
}
next=$(mktemp "$conf.XXXXXX")
daily=$(mktemp "$backup.XXXXXX")
trap finish EXIT
trap 'exit 1' HUP INT TERM

cat >"$daily" <<'EOF'
#!/bin/sh
# trove-vault-backup-1
# Two weeks of copies. On the same disk: they do not survive losing the device.
set -eu
umask 077
store=/var/lib/trove-vault-backup
copies=$store/vaultwarden
pending=$store/.vaultwarden-pending
populated=$store/.vaultwarden-populated
ready=$store/.vaultwarden-ready

# Setup and the nightly job operate only on the stock Alpine data layout.
# Never infer the active database from an HTTP response or source a settings
# file as root. Reject explicit path overrides, keeping their values private.
if [ "$#" = 0 ] || [ "$1" = layout ]; then
	folder=/var/lib/vaultwarden
	for cfg in /etc/conf.d/vaultwarden "$folder/.env" "$folder/config.json"; do
		[ ! -L "$cfg" ] || { echo "Check the link at $cfg." >&2; exit 1; }
		[ -e "$cfg" ] || continue
		if [ ! -f "$cfg" ] || ! awk -v folder="$folder" '
			/^[[:space:]]*#/ { next }
			{
				if (tolower($0) ~ /"(database_url|data_folder|attachments_folder|sends_folder|rsa_key_filename)"[[:space:]]*:/) exit 1
				sub(/[[:space:]]*#.*/, "")
				sub(/^[[:space:]]*(export[[:space:]]+)?/, "")
				if ($0 ~ /^DATA_FOLDER[[:space:]]*=/) {
					sub(/^DATA_FOLDER[[:space:]]*=[[:space:]]*["\047]?/, "")
					sub(/["\047]?[[:space:]]*$/, "")
					if ($0 == folder || $0 == folder "/") next
					exit 1
				}
				if ($0 ~ /(^|[;[:space:]])(ENV_FILE|CONFIG_FILE|DATABASE_URL|DATA_FOLDER|ATTACHMENTS_FOLDER|SENDS_FOLDER|RSA_KEY_FILENAME)(_FILE)?[[:space:]]*=/) exit 1
			}
		' "$cfg"; then
			echo "Check the storage settings in $cfg. This job only supports the default SQLite database and files under $folder." >&2
			exit 1
		fi
	done
	if [ "$#" != 0 ]; then exit 0; fi
fi

# Fail closed on an interrupted install or an unexpected export directory.
check_store() {
	[ ! -L "$store" ] && [ ! -L "$store/.vaultwarden-lock" ] || exit 1
	case $(stat -c '%u:%a' "$store") in
	0:700|0:710) ;;
	*) echo "Check $store. It must be private and belong to root." >&2; exit 1 ;;
	esac
}
if [ "${1:-}" = init ]; then
	mkdir -p "$store"
	check_store
	exit 0
fi

# Setup holds the same live-data lock as the scheduled job. The original
# job did not take it. Its shell holds the old script open while it runs.
prepare() {
	check_store
	[ -f "$store/.vaultwarden-lock" ] || { echo "Run Update or reconfigure to finish setting up vault backups." >&2; exit 1; }
	retired=/etc/periodic/.vaultwarden-retired
	if [ -f "$retired" ]; then
		# Check only this inode. Verify that fuser can see our own open
		# descriptor before relying on its no-match result.
		exec 6<"$retired"
		fuser -s "$retired" 6<&- || { echo "Cannot check the retired vault backup job. Check fuser before retrying." >&2; exit 1; }
		exec 6<&-
		if fuser -s "$retired"; then
			echo "The previous vault backup job is still running. Wait for it to finish and retry." >&2
			exit 1
		else
			[ "$?" = 1 ] || exit 1
		fi
		rm "$retired"
	fi

	# Keep legacy exports on their own disk, outside the path an older
	# Trove would send. Never change permissions on /var/backups.
	if [ ! -e /var/backups/vaultwarden ] && [ ! -f /var/backups/.vaultwarden-lock ]; then return 0; fi
	exec 7<"$store/.vaultwarden-lock"
	flock -n 7 || { echo "A vault copy is being sent. Retry when it finishes." >&2; exit 1; }
	if [ -f /var/backups/.vaultwarden-lock ]; then
		exec 6</var/backups/.vaultwarden-lock
		flock -n 6 || { echo "A legacy copy is being sent. Retry when it finishes." >&2; exit 1; }
		for flag in .vaultwarden-pending .vaultwarden-since .vaultwarden-populated; do
			[ -f "/var/backups/$flag" ] || continue
			[ ! -e "$store/$flag" ] || { echo "Check both versions of $flag before continuing." >&2; exit 1; }
			mv "/var/backups/$flag" "$store/$flag"
		done
	fi
	if [ -d /var/backups/vaultwarden ]; then
		[ ! -L /var/backups/vaultwarden ] || exit 1
		kept=$(mktemp -d /var/backups/.vaultwarden-legacy.XXXXXX)
		[ -f "$store/.vaultwarden-since" ] || : >"$store/.vaultwarden-since"
		mv /var/backups/vaultwarden "$kept/export"
		echo "Legacy export kept in $kept/export."
	fi
	exec 6<&-
	exec 7<&-
}
if [ "${1:-}" = prepare ]; then prepare; exit 0; fi

# An export may be older than a private copy. Establish that each snapshot
# is empty independently. Older private directories can be root-only.
empty_copy() {
	[ -f "$1/db.sqlite3" ] && [ ! -L "$1/db.sqlite3" ] && [ ! -L "$1" ] &&
		[ ! -s "$1/db.sqlite3-wal" ] && [ ! -s "$1/db.sqlite3-journal" ] || return 1
	# A private database identical to the verified empty export needs
	# no extra access for the service user. Never parse SQLite as root.
	if [ -n "$verified" ] && cmp -s "$1/db.sqlite3" "$verified"; then return 0; fi
	# Pass only this file, never access to the private backup directory.
	# SQLite may resolve an inherited working directory via its full path.
	# shellcheck disable=SC2016 # Expanded by the unprivileged shell.
	n=$(su -s /bin/sh "$owner" -c '
		set -eu
		umask 077
		tmp=$(mktemp -d /var/tmp/vault-check.XXXXXX)
		trap "rm -rf $tmp" EXIT
		cd "$tmp"
		cat >db.sqlite3
		ok=$(sqlite3 db.sqlite3 "PRAGMA integrity_check")
		[ "$ok" = ok ]
		sqlite3 db.sqlite3 "SELECT count(*) FROM users"
	' 7<&- 8<&- 9<&- <"$1/db.sqlite3") || return 1
	[ "$n" = 0 ]
}
allow_empty() {
	if grep -q '^export SIGNUPS_ALLOWED=false$' /etc/conf.d/vaultwarden; then return 1; fi
	[ ! -f "$pending" ] || return 0
	[ ! -f "$populated" ] || return 1
	owner=$(stat -c %U /var/lib/vaultwarden) || return 1
	[ "$owner" != root ] && [ ! -L /var/lib/vaultwarden/backups ] || return 1
	verified=
	[ ! -L "$copies" ] || return 1
	for dir in "$copies"/* /var/backups/.vaultwarden-legacy.*/export/*; do
		[ -e "$dir" ] || [ -L "$dir" ] || continue
		empty_copy "$dir" || return 1
		verified=$dir/db.sqlite3
	done
	for dir in /var/lib/vaultwarden/backups/*; do
		[ -e "$dir" ] || [ -L "$dir" ] || continue
		empty_copy "$dir" || { echo "Cannot confirm that $dir is empty." >&2; return 1; }
	done
}
if [ "${1:-}" = empty ]; then
	allow_empty || { echo "No accounts found. Check the private and exported backups before reconfiguring. Keep any unreadable copy and restore a verified vault." >&2; exit 1; }
	exit 0
fi

# Read both a staged import and a completed snapshot as the vault owner.
# Compare the actual files with the database, since even a successful
# extraction or recursive copy can be missing an attachment.
if [ "${1:-}" = copy ] || [ "${1:-}" = check ]; then
	if [ "$1" = copy ]; then
		sqlite3 -readonly -cmd '.timeout 1000' db.sqlite3 ".backup $2/db.sqlite3"
		# A snapshot inherits WAL mode. Make only this private copy
		# self-contained so a read-only backup client needs no sidecars.
		[ -s "$2/db.sqlite3" ] &&
			[ "$(sqlite3 "$2/db.sqlite3" 'PRAGMA journal_mode=DELETE')" = delete ] ||
			{ echo "Cannot prepare the vault database for read-only access." >&2; exit 1; }
		for f in attachments sends rsa_key*; do
			[ ! -e "$f" ] || cp -a "$f" "$2/"
		done
	fi
	cd "$2"
	[ -s db.sqlite3 ] || exit 1
	special=$(find . ! -type d ! -type f -print -quit)
	[ -z "$special" ] || { echo "The vault copy must contain only regular files and folders." >&2; exit 1; }
	# Let SQLite clean up its WAL sidecars when closing this private copy.
	if ! integrity=$(sqlite3 db.sqlite3 'PRAGMA integrity_check') || [ "$integrity" != ok ]; then
		echo "Vault database failed its integrity check. Keep the last good copy." >&2
		exit 1
	fi
	sqlite3 db.sqlite3 'SELECT count(*) FROM users'
	tables=$(sqlite3 db.sqlite3 "SELECT lower(name) FROM sqlite_master WHERE lower(name) IN ('attachments','sends')")
	list=$(mktemp .attachments.XXXXXX)
	trap 'rm -f "$list"' EXIT
	case $tables in *attachments*)
		sqlite3 -batch -noheader -separator '|' db.sqlite3 "SELECT 'attachments', cipher_uuid, id, file_size FROM attachments" >"$list" ;;
	esac
	case $tables in *sends*)
		# Text Sends have no file. File Sends store the ID and size in JSON.
		kind=$(sqlite3 db.sqlite3 "SELECT name FROM pragma_table_info('sends') WHERE name IN ('atype','type') ORDER BY name LIMIT 1")
		[ -n "$kind" ] || { echo "Cannot verify this Send format. Keep the previous copy." >&2; exit 1; }
		sqlite3 -batch -noheader -separator '|' db.sqlite3 "
			SELECT 'sends', uuid,
				CASE WHEN $kind=1 THEN coalesce(json_extract(data,'$.Id'),json_extract(data,'$.id')) END,
				coalesce(json_extract(data,'$.Size'),json_extract(data,'$.size'))
			FROM sends WHERE $kind IS NOT 0" >>"$list" || { echo "Cannot read file Send references." >&2; exit 1; } ;;
	esac
	while IFS='|' read -r folder parent id size; do
		case "$folder" in attachments|sends) ;; *) exit 1 ;; esac
		case "$parent/$id" in
		/*|*/|*/*/*|*[!a-zA-Z0-9._/-]*|./*|../*|*/.|*/..) echo "Invalid file reference in $folder. Check the vault version." >&2; exit 1 ;;
		esac
		case $size in ''|*[!0-9]*) echo "Unknown file size in $folder. Check the vault version." >&2; exit 1 ;; esac
		[ "${3:-}" != database ] || continue
		file=$folder/$parent/$id
		if [ -L "$folder" ] || [ -L "$folder/$parent" ] || [ -L "$file" ] ||
			[ ! -f "$file" ] || [ "$(stat -c %s "$file")" != "$size" ]; then
			echo "A file in $folder is missing or has the wrong size. Restore the complete folder from the same backup." >&2
			exit 65
		fi
	done <"$list"
	exit 0
fi

cd /var/lib/vaultwarden
exec 8<.
flock -n 8 || { echo "The vault is busy. No copy was made." >&2; exit 1; }
if [ -d /etc/conf.d/.vaultwarden-import ]; then
	echo "Finish recovering the vault before making another backup." >&2
	exit 1
fi
prepare
[ -s db.sqlite3 ] || { echo "The vault database is missing." >&2; exit 1; }
[ ! -L backups ] || exit 1
mkdir -p backups
day=$(date +%F)
out=backups/$day
tmp=$(mktemp -d backups/.daily.XXXXXX)
snapshot=
send=
keep_day=false
published=false
# Keep the last complete copy until its replacement is ready, even on a
# second run on the same day. Never merge in stale attachments.
cleanup() {
	trap '' HUP INT TERM
	[ -z "$snapshot" ] || su -s /bin/sh "$user" -c "rm -rf $snapshot" 7<&- 8<&-
	if [ -e "$tmp/previous" ] && [ ! -e "$out" ]; then
		mv "$tmp/previous" "$out" || { echo "Previous copy in $tmp/previous" >&2; exit 1; }
	fi
	if { $keep_day || ! $published; } && [ -e "$tmp/previous" ]; then
		echo "Keep the previous daily copy in $PWD/$tmp/previous." >&2
	else
		rm -rf "$tmp"
	fi
	if [ -n "$send" ]; then
		if [ -e "$send/previous" ] && [ ! -e "$copies" ]; then
			mv "$send/previous" "$copies" || { echo "Previous copy in $send/previous" >&2; exit 1; }
		fi
		if ! $published && [ -e "$send/previous" ]; then
			echo "Keep the previous export in $send/previous." >&2
			exit 1
		fi
		rm -rf "$send"
	fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
# SQLite and the vault files are read as their owner. The older backups
# directory can be accessible only to root.
user=$(stat -c %U .)
[ "$user" != root ] || exit 1
# Receipts use whole seconds. A copy made within the migration second
# must be distinguishable from a receipt for the previous vault.
for marker in "$pending" "$store/.vaultwarden-since"; do
	[ -f "$marker" ] || continue
	stamp=$(stat -c %Y "$marker")
	if [ "$(date +%s)" -le "$stamp" ]; then
		sleep 1
		[ "$(date +%s)" -gt "$stamp" ] || { echo "Check the server clock before making a vault copy." >&2; exit 1; }
	fi
done
name=.snapshot.${tmp##*.}
su -s /bin/sh "$user" -c "umask 077; mkdir $name" 8<&-
snapshot=$name
# shellcheck disable=SC2016 # Expanded by the vault owner.
accounts=$(su -s /bin/sh "$user" -c 'exec sh -eu -s -- copy "$1"' sh "$snapshot" 8<&- </etc/periodic/daily/vaultwarden-backup)
case $accounts in ''|*[!0-9]*) echo "Cannot verify the account count in the backup." >&2; exit 1 ;; esac
if [ "$accounts" = 0 ]; then sh "$0" empty; fi
# The sender holds a shared lock from selection through verification.
exec 7<"$store/.vaultwarden-lock"
flock -n 7 || { echo "A vault copy is being sent. Retry the backup when it finishes." >&2; exit 1; }
# A populated local snapshot can predate closing sign-ups and survive
# even when the previous export is still the empty first vault.
if [ "$accounts" -gt 0 ]; then : >"$populated"; else rm -f "$populated"; fi
# The dated copy may be the only remaining good backup of the old vault.
if [ ! -f "$ready" ] || [ -f "$pending" ]; then keep_day=true; fi
mv "$snapshot" "$tmp/$day"
snapshot=
[ ! -e "$out" ] || mv "$out" "$tmp/previous"
mv "$tmp/$day" "$out"
# The newest copy where Trove can read it, to send it off the device with the
# rest. The vault in it is encrypted with your master password.
if id trove-app >/dev/null 2>&1; then
	send=$(mktemp -d "$store/.vaultwarden.XXXXXX")
	mkdir "$send/new"
	cp -a "$out" "$send/new/"
	chown -R root:trove-app "$send/new"
	chmod -R u=rwX,g=rX,o= "$send/new"
	if [ ! -f "$ready" ]; then : >"$send/ready"; fi
	[ ! -e "$copies" ] || mv "$copies" "$send/previous"
	mv "$send/new" "$copies"
	# Until this point an older, still intact copy can belong to a different
	# vault. Keep the import time to distinguish earlier off-device copies.
	# Test through the same parent and user as the sender.
	# shellcheck disable=SC2016 # Expanded by trove-app.
	if ! su -s /bin/sh trove-app -c '[ -s "$1" ] && head -c 1 "$1" >/dev/null' sh "$copies/$day/db.sqlite3" 7<&- 8<&- ||
		{ [ -f "$send/ready" ] && ! mv "$send/ready" "$ready"; } ||
		{ [ -f "$pending" ] && ! mv "$pending" "$store/.vaultwarden-since"; }; then
		echo "Could not confirm a readable vault export. Check the Trove backup directory." >&2
		# Put the previous export back via cleanup. Keep both if that fails.
		mv "$copies" "$send/new" || { echo "Check $copies and $send before retrying." >&2; send=; }
		exit 1
	fi
	published=true
elif [ -f "$pending" ]; then
	echo "Cannot publish the imported vault. Check the Trove installation." >&2
	exit 1
fi
set -- backups/[0-9][0-9][0-9][0-9]-[01][0-9]-[0-3][0-9]
while [ "$#" -gt 14 ]; do
	rm -rf "$1"
	shift
done
EOF

sh "$daily" layout
install_backup() {
	if [ -f "$backup" ] && ! grep -qx '# trove-vault-backup-1' "$backup"; then
		[ "$backup" -ef "$retired" ] || ln "$backup" "$retired"
	fi
	chmod 755 "$daily"
	mv "$daily" "$backup"
	# Only Trove may traverse the root-owned export parent. Keep the
	# sender's lock inode stable across every export and setup.
	sh "$backup" init
	exec 7>>"$store/.vaultwarden-lock"
	if id trove-app >/dev/null 2>&1; then
		chgrp trove-app "$store" "$store/.vaultwarden-lock"
		chmod 640 "$store/.vaultwarden-lock"
		chmod 710 "$store"
	fi
}
# An explicit upgrade must retire the legacy job even if the vault turns
# out to be missing or unsafe to restart. Imports still need confirmation.
if [ "${1:-}" != --import ] && [ -f "$backup" ]; then install_backup; fi

apk add -q vaultwarden vaultwarden-openrc vaultwarden-web-vault sqlite argon2 7<&- 9<&-
# A first installation can have created a new configuration.
if [ -f "$daily" ]; then sh "$daily" layout; else sh "$backup" layout; fi
host=$(tailscale status --json | sed -n 's/.*"DNSName": "\([^"]*\)\.",.*/\1/p' | head -n 1)
[ -n "$host" ] || fail "Tailscale is not connected."

# Until it first starts the folder is root's. Never unpack or open the
# uploaded database as root.
[ ! -L "$data" ] || fail "Check the vault data directory."
[ "$(stat -c %U "$data")" != root ] || chown vaultwarden:vaultwarden "$data"
user=$(stat -c %U "$data")
[ "$user" != root ] || fail "The vault needs an unprivileged owner."

database_only=false
count=0
if [ "${1:-}" = --import ]; then
	# Pin the file we read. Older Trove versions can still rename another
	# upload over this one without taking the directory lock.
	hold=$(as_app mktemp -d "$trove/.vaultwarden-import.XXXXXX")
	as_app ln "$upload" "$hold/source"
	keep_source=true
	check_upload "$hold/source" "$2"
	work=$(mktemp -d /var/tmp/vaultwarden-import.XXXXXX)
	as_app cat "$hold/source" >"$work/file"
	mkdir "$work/files"
	chown -R "$user" "$work"
	case $(od -An -tx1 -N16 "$work/file" | tr -d ' \n') in
	53514c69746520666f726d6174203300) database_only=true; as_vault mv "$work/file" "$work/files/db.sqlite3" ;;
	504b0304*) as_vault unzip -q "$work/file" -d "$work/files" </dev/null ;;
	1f8b*) as_vault tar -kxzf "$work/file" -C "$work/files" ;;
	*) as_vault tar -kxf "$work/file" -C "$work/files" ;;
	esac

	# A full archive can itself contain backups and before-import-* trees.
	# Accept the root or a single wrapper, never search through histories.
	stage=$(as_vault mktemp -d "$data/.incoming.XXXXXX")
	as_vault sh -eu -s -- "$work" "$stage" <<-'SH'
		cd "$1/files"
		special=$(find . ! -type d ! -type f -print -quit)
		[ -z "$special" ] || { echo "Upload only regular files and folders." >&2; exit 1; }
		stage=$2
		if [ ! -f db.sqlite3 ]; then
			wrapper=
			for entry in ./* ./.[!.]* ./..?*; do
				[ -e "$entry" ] || continue
				if [ "$entry" = ./.DS_Store ] && [ -f "$entry" ]; then continue; fi
				if [ "$entry" = ./__MACOSX ] && [ ! -f "$entry/db.sqlite3" ]; then continue; fi
				if [ -n "$wrapper" ]; then wrapper=; break; fi
				wrapper=$entry
			done
			if [ -z "$wrapper" ] || [ ! -f "$wrapper/db.sqlite3" ]; then
				echo "Put db.sqlite3 at the top of the archive or in one enclosing folder." >&2
				exit 1
			fi
			cd "$wrapper"
		fi
		for f in attachments sends; do
			[ ! -e "$f" ] || [ -d "$f" ] || { echo "Expected a folder for $f." >&2; exit 1; }
		done
		for f in db.sqlite3* attachments sends rsa_key*; do
			[ -e "$f" ] || continue
			cp -R "$f" "$stage/"
			diff -qr "$f" "$stage/$f" >/dev/null
		done
	SH
	rm -rf "$work"
	work=
	if $database_only; then
		echo "A lone database can omit recent committed changes in db.sqlite3-wal. Prefer a consistent SQLite snapshot or the complete stopped server folder." >&2
		echo "Database only. The vault will be served without attachments or Send files. Missing files will prevent complete backups." >&2
		count=$(as_vault sh -eu -s -- check "$stage" database <"$daily")
	else
		count=$(as_vault sh -eu -s -- check "$stage" <"$daily")
	fi
	echo "The uploaded vault has $count account(s)."
	if [ ! -d "$stage/attachments" ]; then
		echo "The upload has no attachments. Existing ones will only be in the old copy."
	fi
	printf 'Import it and replace any vault on this server (a copy is kept)? [y/N] '
	read -r answer
	[ "$answer" = y ] || [ "$answer" = Y ] || { echo "Nothing changed."; exit 0; }
fi
exec 8<"$data"
flock -n 8 || fail "A vault backup is running. Please retry setup when it finishes."
previous=false
db=$data/db.sqlite3
if [ -s "$db" ]; then previous=true; fi
installed=$previous
if ! $previous; then
	for known in "$info" "$db"* "$data"/rsa_key* "$data"/config.json "$data"/attachments/* "$data"/sends/* \
		"$data"/backups/*/db.sqlite3 "$data"/before-import-* "$data"/before-update-* "$data"/failed-update-* \
		"$copies" "$pending" "$store/.vaultwarden-populated" "$store/.vaultwarden-ready" "$store/.vaultwarden-since" \
		/var/backups/vaultwarden /var/backups/.vaultwarden-legacy.* /var/backups/.vaultwarden-populated /var/backups/.vaultwarden-pending \
		/etc/runlevels/*/vaultwarden; do
		if [ -e "$known" ] || [ -L "$known" ]; then installed=true; break; fi
	done
	if [ ! -f "$first" ] && { [ -f "$backup" ] || grep -q '^# trove-begin$' "$conf"; }; then installed=true; fi
fi
if ! $installed; then echo empty >"$first"; fi
if [ -f "$daily" ]; then install_backup; fi
sh "$backup" prepare
if [ -n "$hold" ]; then
	check_upload "$upload" "$2"
	[ "$upload" -ef "$hold/source" ] || fail "The upload changed. Select the waiting vault again."
elif $previous; then
	# A restart can migrate the live database even if startup then fails.
	# Take a verified, private copy without replacing any previous backup.
	before=$(as_vault mktemp -d "$data/before-update-XXXXXX")
	count=$(cd "$data" && as_vault sh -eu -s -- copy "$before" <"$backup") || {
		# A confirmed database-only recovery may still need publication.
		# Keep its source and require the normal full check for every export.
		if [ "$?" = 65 ] && [ -f "$pending" ] && [ "$(cat "$pending")" = true ]; then
			echo "The private copy is incomplete. Retrying setup for the database-only recovery." >&2
		else
			fail "Cannot verify a pre-restart copy. Check the vault database and files before reconfiguring."
		fi
	}
	if [ "$count" = 0 ]; then sh "$backup" empty; fi
elif $installed; then
	# A missing database on an installed server must not turn reconfiguration
	# into a fresh vault. A deliberate import remains available for recovery.
	fail "The installed vault database is missing or empty. Restore db.sqlite3 and its files from a verified backup before reconfiguring."
fi
case $count in ''|*[!0-9]*) fail "Could not count the vault accounts." ;; esac
signups=true
if [ "$count" -gt 0 ]; then signups=false; fi

# The key to Vaultwarden's own settings page (/admin). It keeps only a hash;
# Trove gets the key, to show it to you when you are signed in.
last_url=
if [ -f "$info" ]; then
	details=$(as_app cat "$info")
	token=$(printf '%s\n' "$details" | sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p')
	[ -n "$token" ] || fail "Could not read the previous administration key."
	if [ -z "$stage" ]; then
		last_url=$(printf '%s\n' "$details" | sed -n 's|.*"url":"\(https://[a-zA-Z0-9.:-]*\)".*|\1|p')
	fi
else
	token=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
fi
hashed=$(printf %s "$token" | argon2 "$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')" -id -e -k 19456 -t 2 -p 1)
sed '/^# trove-begin$/,/^# trove-end$/d' "$conf" >"$next"
cat >>"$next" <<EOF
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

if [ -n "$stage" ]; then
	flock -n 7 || fail "A vault copy is being sent. Retry the import when it finishes."
fi
rc-update add crond default >/dev/null || echo "Check whether cron starts at boot." >&2
rc-service crond start 7<&- 8<&- 9<&- >/dev/null || echo "Check that cron is running for daily copies." >&2
# Keep a previously saved address during ordinary reconfiguration. Only
# record a new address when publication succeeds.
store_info() {
	# shellcheck disable=SC2016 # Expanded by trove-app.
	as_app sh -eu -c '
		tmp=$(mktemp "$1.XXXXXX")
		if ! cat >"$tmp" || [ ! -s "$tmp" ] || ! mv -T "$tmp" "$1"; then
			rm -f "$tmp"
			exit 1
		fi
	' sh "$info"
}
write_info() {
	id trove-app >/dev/null 2>&1 || return 0
	printf '{"url":"%s","token":"%s","published":%s}\n' "$1" "$token" "$2" | store_info
}

# Rename before deleting, then check the identity again. A concurrent
# replacement from an older Trove must survive even a race at cleanup.
consume_upload() {
	if [ "$upload" -ef "$hold/source" ]; then
		as_app mv -T "$upload" "$hold/used"
		if [ "$hold/used" -ef "$hold/source" ]; then
			as_app rm "$hold/used"
			return
		fi
		as_app ln "$hold/used" "$upload" || fail "Another upload was saved in $hold/used."
		as_app rm "$hold/used"
	fi
	echo "The waiting upload changed. Check it in Trove." >&2
}

mkdir "$recovery"
phase=preparing
: >"$recovery/runlevels"
cp -p "$conf" "$recovery/conf"
if [ -f "$info" ]; then as_app cat "$info" >"$recovery/info"; fi
echo "Previous settings saved in $recovery/conf." >"$recovery/paths"
if [ -n "$stage" ]; then
	old=$(as_vault mktemp -d "$data/before-import-$(date +%Y%m%d-%H%M%S).XXXXXX")
	printf '%s\n' "Moving previous files from $data to $old" "Staged import: $stage" "Original upload: $hold/source" >>"$recovery/paths"
	suspend_boot
	# Older readers know only the export path. Put the old vault's last
	# complete copy out of their reach before touching the live files.
	if [ -d "$copies" ]; then
		saved=$(mktemp -d "$store/.vaultwarden-before.XXXXXX")
		echo "Previous export: $saved/export" >>"$recovery/paths"
		mv "$copies" "$saved/export"
	fi
	if [ ! -f "$pending" ]; then
		new_pending=true
		echo "$database_only" >"$pending"
	fi
	phase=saving
	service stop
	move_vault "$data" "$old"
	echo "All previous files saved. Installing the staged import." >>"$recovery/paths"
	phase=installing
	move_vault "$stage" "$data"
else
	if [ -n "$before" ]; then
		echo "Private pre-restart copy: $before" >>"$recovery/paths"
		keep_before=true
		suspend_boot
	fi
	phase=configuring
fi
mv "$next" "$conf"
phase=starting
service restart
healthy "$count" || fail "Vaultwarden did not stay up with the expected accounts. Check the server version."
if $signups && [ "$observed" -gt 0 ]; then
	# The first account may have arrived after the snapshot. Apply the
	# same restrictive setting a second setup would have requested.
	signups=false
	count=$observed
	service stop
	registered=$(as_vault mktemp -d "$data/before-update-XXXXXX")
	echo "Newly registered account files: $registered" >>"$recovery/paths"
	transfer_vault "$data" "$registered" copy
	echo "Files including the new account kept in $registered."
	sed '/^# trove-begin$/,/^# trove-end$/s/^export SIGNUPS_ALLOWED=true$/export SIGNUPS_ALLOWED=false/' "$conf" >"$next"
	mv "$next" "$conf"
	service restart
	healthy "$count" || fail "Vaultwarden failed while updating sign-ups. Check its settings."
fi
updating_info=true
write_info "$last_url" false
phase=ready
restore_boot
if [ -f "$first" ] && [ ! -s "$recovery/runlevels" ] && [ ! -L /etc/runlevels/default/vaultwarden ]; then
	rc-update add vaultwarden default
	[ -L /etc/runlevels/default/vaultwarden ] || fail "Could not enable Vaultwarden at boot."
fi
rm -f "$first"
if [ -n "$old" ]; then
	if ! $new_pending; then echo "$database_only" >"$pending"; fi
	echo "Imported. What was here before is in $old."
	if [ -n "$saved" ]; then echo "Previous export kept in $saved/export."; fi
	consume_upload
fi
rm -rf "$recovery"
phase=
exec 7<&-
exec 8<&-
incomplete=false
"$backup" 9<&- || {
	result=$?
	# Only an explicitly confirmed database-only import can be served
	# with missing attachments. Never export such a copy as complete.
	if [ "$result" = 65 ] && [ -f "$pending" ] && [ "$(cat "$pending")" = true ]; then
		incomplete=true
	else
		fail "Vaultwarden is running, but the backup failed. Resolve the backup error and run Update or reconfigure again."
	fi
}
if [ ! -f "$pending" ]; then keep_source=false; fi
tailscale serve --bg --https=8443 8222 9<&- || fail "Vaultwarden is running locally. Publication failed. Run setup again."
write_info "https://$host:8443" true
if [ -n "$before" ] && (cd "$data/backups/$(date +%F)" && as_vault diff -qr "$before" . >/dev/null); then
	# Remove our temporary copy only when the new backup is identical.
	keep_before=false
fi
if $signups; then
	echo "Now create your account at https://$host:8443, then run this again and verify sign-ups in settings."
else
	echo "Vaultwarden is at https://$host:8443. Check sign-ups in its settings."
fi
if [ -f "$data/config.json" ]; then
	echo "Saved Vaultwarden settings can override setup. Check that sign-ups are off after creating your account." >&2
fi
if $incomplete; then fail "No complete backup can be published until the missing vault files are restored."; fi
