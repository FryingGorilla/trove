#!/bin/sh
# A workspace for Trove's chat, on the server: a small Linux of its own, where a
# model runs scripts and makes files without asking you each time.
#
#   sudo sh trove-app/workspace.sh           # makes it, or brings it up to date
#   sudo sh trove-app/workspace.sh repair    # also allows an older worker after rollback
#   sudo sh trove-app/workspace.sh remove    # takes it away, with what is in it
#
# What runs in there
#   - is a user who owns nothing else, and can never become another one;
#   - sees its own files only, on a disk of its own that cannot fill the server;
#   - has no network. Trove lets single commands onto the internet when you allow
#     it, and none to your home network or your tailnet;
#   - goes first when memory runs short, and last when the processor is busy.
set -eu

dir=${WORKSPACE_DIR:-/var/lib/trove-workspace}
data=${TROVE_DATA:-/var/lib/trove}
owner=${TROVE_USER:-trove-app}
trove=${TROVE_BIN:-/usr/local/bin/trove}
user="trove-work"
# The most its files may take. The disk takes that room only as it fills.
gb=${WORKSPACE_GB:-6}
alpine=${ALPINE_MIRROR:-https://dl-cdn.alpinelinux.org/alpine/latest-stable}
root=$dir/root

say() { echo "workspace: $*"; }
fail() { say "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || fail "run it with sudo"
# Closing the last descriptor releases the lock, even on a crash. Keep the
# file in place, and never pass the descriptor to the supervisor.
if ! command -v flock >/dev/null; then
	busybox --list | grep -qx flock || fail "need flock or the BusyBox flock applet"
	flock() { busybox flock "$@"; }
fi
umask 077
lock=/run/trove-workspace.setup.lock
exec 9>>"$lock"
flock -n 9 || fail "another setup or removal may already be running"
workspace_service() { rc-service trove-workspace "$@" 9>&-; }
was_running=no
resume=no
new_launcher=
new_init=
finish() {
	rm -f "$lock.stopping"
	[ -z "$new_launcher" ] || rm -f "$new_launcher"
	[ -z "$new_init" ] || rm -f "$new_init"
	# A failed or interrupted stop can still have stopped the worker.
	if [ "$resume" = stopping ] && ! workspace_service status >/dev/null 2>&1; then
		resume=yes
	fi
	# A download can fail or be interrupted without changing the packages.
	if [ "$resume" = check ] && [ -n "$before" ] &&
		after=$(packages) && [ "$after" = "$before" ] && strip_privileges; then
		resume=yes
	fi
	if [ "$resume" = yes ]; then
		say "Starting the workspace again."
		workspace_service start || say "could not restart the previous workspace" >&2
	fi
}
trap finish EXIT
trap 'exit 1' HUP INT TERM

stop() {
	# Tell a new launch to stand down before looking for a check in progress.
	echo "$$" >"$lock.stopping"
	if read -r worker launcher born phase _ 2>/dev/null </run/trove-workspace.worker &&
		[ "$phase" = checking ] && read -r _ stat 2>/dev/null <"/proc/$worker/stat"; then
		# shellcheck disable=SC2086 # fields 3 onwards, past the name
		set -- ${stat##*) }
		if [ "${2:-}" = "$launcher" ] && [ "${20:-}" = "$born" ]; then
			fail "the disk is still being prepared. Check progress with sudo rc-service trove-workspace ready"
		fi
	fi
	[ -x /etc/init.d/trove-workspace ] || return 0
	if [ "$was_running" = yes ]; then resume=stopping; fi
	workspace_service stop >/dev/null || fail "could not stop the old workspace"
}

if [ "${1:-}" = remove ]; then
	stop
	rc-update del trove-workspace default >/dev/null 2>&1 || true
	rm -f /etc/init.d/trove-workspace /usr/local/sbin/trove-workspace /var/log/trove-workspace.log
	rm -rf --one-file-system "$dir" 2>/dev/null || rm -rf "$dir"
	deluser "$user" 2>/dev/null || true
	say "gone"
	exit
fi

[ -d "$data" ] || fail "set Trove up first: sudo sh trove-app/setup.sh"
bundle=$(dirname "$0")
if [ "$bundle" -ef /var/lib/trove-deploy/repo.rejected ] ||
	{ [ "$bundle" -ef /var/lib/trove-deploy/repo ] && ! cmp -s "$bundle/trove" "$trove"; }; then
	fail "the checkout differs from the installed Trove. Use a verified local release bundle"
fi
# An update may have rolled the program back but left this newer installer.
legacy=no
repair=no
if [ "${1:-}" = repair ]; then
	[ -f "$dir/disk.img" ] && [ -x /etc/init.d/trove-workspace ] ||
		fail "repair needs an existing workspace disk and service"
	repair=yes
fi
require_trove() {
	help=$("$trove" --help 2>&1 || true)
	case $help in
		*"trove workspace "*"reports readiness"*) legacy=no; return 0 ;;
		*"trove workspace --hub SOCKET [--data DIR]"*)
			if [ "$repair" = yes ]; then legacy=yes; return 0; fi
			fail "this needs a newer Trove. To repair an existing workspace after rollback, run workspace.sh repair"
			;;
	esac
	fail "this version of Trove has no compatible workspace command"
}
require_trove
[ "$legacy" = no ] || say "Older worker. Check Chat to confirm its connection after repair."

# Check the host before stopping a working installation. A restored disk
# needs the checker too. Only making a new one calls for the formatter.
(
	probe=$(mktemp -d "$lock.XXXXXX")
	trap 'rm -f "$probe/a" "$probe/b"; rmdir "$probe"' EXIT
	: >"$probe/a"
	mv -T "$probe/a" "$probe/b" || fail "need mv with -T"
	if [ ! -f "$dir/disk.img" ]; then
		ln -T "$probe/b" "$probe/a" || fail "need ln with -T to create a disk"
	fi
)
if [ -e "$dir/disk.img" ] || [ -L "$dir/disk.img" ]; then
	[ -f "$dir/disk.img" ] || fail "$dir/disk.img is not a regular file"
fi
disk_tools() {
	command -v e2fsck >/dev/null || return 1
	[ -f "$dir/disk.img" ] || command -v mkfs.ext4 >/dev/null
}
disk_tools || apk add -q e2fsprogs
disk_tools || fail "the workspace needs e2fsprogs"
# The host sets the parent-death signal before setup. The copy inside sets it
# again after changing user, which clears it.
setpriv --help 2>&1 | grep -q pdeathsig || apk add -q setpriv
setpriv --help 2>&1 | grep -q pdeathsig || fail "setpriv needs --pdeathsig"

if ! id "$user" >/dev/null 2>&1; then
	addgroup -S "$user" 2>/dev/null || true
	adduser -S -D -H -h /work/home -s /sbin/nologin -G "$user" "$user"
fi
uid=$(id -u "$user")
gid=$(id -g "$user")

in_there() { apk --root "$root" --no-cache --no-progress "$@"; }
packages() { sha256sum "$root/lib/apk/db/installed" "$root/etc/apk/world"; }
# Nothing in there may start as another user.
strip_privileges() { find "$root" -xdev -type f -perm /6000 -exec chmod ug-s {} +; }
repositories=$(printf '%s\n' "$alpine/main" "$alpine/community")
before=
if [ -x /etc/init.d/trove-workspace ] && workspace_service status >/dev/null 2>&1; then
	was_running=yes
	# Fetch the indexes and check the upgrade before interrupting service.
	# A change of mirror may itself be the repair.
	if [ "$(cat "$root/etc/apk/repositories")" = "$repositories" ]; then
		in_there --simulate upgrade -q || fail "could not check for updates. Left the workspace running"
	fi
	before=$(packages 2>/dev/null) || before=
fi
require_trove
stop
resume=$was_running
umask 022
install -d -m 0711 "$dir"
install -d -m 0755 "$root" "$root/etc/apk/keys"
cp /etc/apk/keys/alpine-devel@* "$root/etc/apk/keys/"
printf '%s\n' "$repositories" >"$root/etc/apk/repositories"

say "getting the programs (a few hundred MB, some minutes)"
resume=check
if ! in_there --initdb add -q alpine-baselayout busybox musl-utils setpriv bash coreutils findutils \
	grep sed gawk diffutils patch file less tar gzip bzip2 xz zstd zip unzip curl wget \
	ca-certificates tzdata python3 py3-pip font-dejavu font-liberation ||
	! in_there upgrade -q; then
	fail "could not update the workspace programs"
fi

# Package, and how the model knows it. One that is not to be had is left out.
programs="git:git jq:jq sqlite:sqlite3 ripgrep:rg nodejs:node npm:npm gcc:gcc g++:g++ musl-dev:
make:make ffmpeg:ffmpeg imagemagick:magick rsvg-convert:rsvg-convert graphviz:dot
poppler-utils:pdftotext qpdf:qpdf ghostscript:gs pandoc-cli:pandoc typst:typst
weasyprint:weasyprint tesseract-ocr:tesseract tesseract-ocr-data-eng: tesseract-ocr-data-est:"
libraries="py3-numpy:numpy py3-pandas:pandas py3-scipy:scipy py3-matplotlib:matplotlib
py3-pillow:PIL py3-openpyxl:openpyxl py3-pypdf:pypdf py3-reportlab:reportlab py3-lxml:lxml
py3-beautifulsoup4:bs4 py3-requests:requests py3-yaml:yaml py3-sympy:sympy
py3-scikit-learn:sklearn py3-networkx:networkx py3-qrcode:qrcode py3-pytest:pytest"
names=
for each in $programs $libraries; do names="$names ${each%%:*}"; done
# shellcheck disable=SC2086 # a list of names
in_there add -q $names 2>/dev/null || for name in $names; do
	in_there add -q "$name" 2>/dev/null || say "left out: $name"
done
there() {
	list=
	for each in $1; do
		[ -n "${each#*:}" ] || continue
		in_there info -e "${each%%:*}" >/dev/null 2>&1 || continue
		list="$list${list:+, }${each#*:}"
	done
	echo "$list"
}
resume=no
echo "Alpine Linux on $(apk --print-arch) with bash, curl, python3 and pip ($(there "$libraries")), $(there "$programs")" \
	>"$root/etc/trove-workspace"

install -d "$root/work" "$root/old" "$root/opt/trove" "$root/run/trove" "$root/dev" "$root/proc" "$root/tmp"
sed -i "/^work:/d" "$root/etc/passwd" "$root/etc/group"
echo "work:x:$uid:$gid::/work/home:/bin/bash" >>"$root/etc/passwd"
echo "work:x:$gid:" >>"$root/etc/group"
printf '127.0.0.1 localhost workspace\n::1 localhost\n' >"$root/etc/hosts"
: >"$root/etc/resolv.conf"
cp -L /etc/localtime "$root/etc/localtime" 2>/dev/null || true
strip_privileges
resume=$was_running

make_disk() (
	image=$(mktemp "$dir/disk.XXXXXX")
	trap 'rm -f "$image"' EXIT
	truncate -s "${gb}G" "$image"
	# Only what kernels of any age can read.
	mkfs.ext4 -q -F -m 0 -O none,has_journal,ext_attr,dir_index,filetype,extent,sparse_super,large_file,huge_file,dir_nlink,extra_isize \
		"$image"
	# A disk that appeared while we were formatting must never be replaced.
	ln -T "$image" "$dir/disk.img" || fail "could not put the new disk in place"
)
[ -f "$dir/disk.img" ] || make_disk
chmod 600 "$dir/disk.img"
# Where Trove listens for it.
install -d -m 0711 -o "$owner" -g "$owner" "$data/workspace"

# Write and check both scripts before replacing either installed copy.
install -d /usr/local/sbin
new_launcher=$(mktemp /usr/local/sbin/.trove-workspace.XXXXXX)
new_init=$(mktemp /etc/init.d/.trove-workspace.XXXXXX)
cat >"$new_launcher" <<EOF
#!/bin/sh
# Installed by workspace.sh. Root only for as long as it takes to close the place
# off; what then starts in it is an ordinary user for good.
set -eu
root=$root
record=/run/trove-workspace.worker
# Until we replace /proc these are host process numbers. Field 22 is the
# start time in ticks. The name in field 2 can have spaces.
identify() {
	read -r worker stat </proc/self/stat
	# shellcheck disable=SC2086
	set -- \${stat##*) }
	parent=\$2
	born=\${20}
}
if [ "\${1:-}" != closed ]; then
	# Two at once would spoil the disk: an earlier one goes first.
	pkill -KILL -u $uid || true
	identify
	# On reboot the updater may still be putting the database back. Its
	# two sibling files identify this temporary gap in the executable.
	if [ ! -e "$trove" ] && [ -f "$trove.rejected" ] && [ -f "$trove.restore" ]; then
		echo "\$worker \$parent \$born restoring" >"\$record"
		while [ ! -e "$trove" ] && [ -f "$trove.rejected" ] && [ -f "$trove.restore" ]; do
			sleep 2
		done
	fi
	echo "\$worker \$parent \$born releasing" >"\$record"
	tries=60
	while :; do
		loops=\$(busybox losetup -a)
		case \$loops in *"$dir/disk.img"*) ;; *) break ;; esac
		[ "\$tries" -gt 0 ] || { echo "the disk is still in use"; exit 1; }
		sleep 1
		tries=\$((tries - 1))
	done
	# util-linux --kill-child needs pidfd_open. Keep an open file on the
	# original parent instead: even if its number is reused, this file dies
	# with it. Check after each setpriv in case it died before the signal
	# was armed. Killing PID 1 takes the whole new PID namespace with it.
	exec 3</proc/\$\$/stat 4</proc/\$\$/stat
	exec busybox unshare -m -p -n -u -i -f --propagation private \\
		setpriv --pdeathsig KILL "\$0" closed
fi
[ "\$\$" = 1 ] || { echo "no private PID namespace"; exit 1; }
read -r launcher _ state _ <&3 || exit 1
case \$state in Z|X|x) exit 1 ;; esac
exec 3<&-
hostname workspace
busybox ip link set lo up
# Record both ends of this fork before dropping privileges.
identify
echo "\$worker \$launcher \$born checking" >"\$record"
# A marker left by a dead installer no longer names an open lock.
if read -r owner 2>/dev/null <"$lock.stopping" && [ "/proc/\$owner/fd/9" -ef "$lock" ]; then
	exit 1
fi
e2fsck -p $dir/disk.img || [ "\$?" = 1 ]
# BusyBox uses the original mount and loop interfaces even on new Alpine.
mount() { busybox mount "\$@"; }
mount --bind "\$root" "\$root"
mount -t ext4 -o loop,discard,noatime,nosuid,nodev $dir/disk.img "\$root/work"
rm -rf "\$root/work/tmp"
install -d -m 0700 -o $uid -g $gid "\$root/work" "\$root/work/tmp" "\$root/work/home" "\$root/work/chats"
mount --bind "\$root/work/tmp" "\$root/tmp"
# Older workers report their first connection on stderr. Mark its owner on
# every launch. The kernel keeps at most 15 bytes of the program name.
echo "workspace worker \$worker" >&2
echo "\$worker \$launcher \$born starting $(basename "$trove" | cut -b 1-15)" >"\$record"
mount --bind $data/workspace "\$root/run/trove"
mount --bind $(dirname "$trove") "\$root/opt/trove"
mount -t proc -o nosuid,nodev,noexec proc "\$root/proc"
mount -t tmpfs -o nosuid,noexec,mode=0755,size=64k dev "\$root/dev"
for device in null:3 zero:5 full:7 random:8 urandom:9; do
	mknod -m 0666 "\$root/dev/\${device%:*}" c 1 "\${device#*:}"
done
ln -s /proc/self/fd "\$root/dev/fd"
ln -s /proc/self/fd/0 "\$root/dev/stdin"
ln -s /proc/self/fd/1 "\$root/dev/stdout"
ln -s /proc/self/fd/2 "\$root/dev/stderr"
mkdir "\$root/dev/shm"
mount -t tmpfs -o nosuid,nodev,mode=1777,size=128m shm "\$root/dev/shm"
for part in "\$root" "\$root/run/trove" "\$root/opt/trove"; do
	mount -o remount,bind,ro,nosuid,nodev "\$part" "\$part"
done
# First to go when memory runs out, and last in line for the processor.
echo 1000 >/proc/self/oom_score_adj
# Some shells call the number of processes -p.
ulimit -u 400 2>/dev/null || ulimit -p 400
ulimit -c 0
cd "\$root"
busybox pivot_root . old
exec busybox chroot . /bin/busybox sh -ec '
	busybox umount -l /old
	cd /
	exec nice -n 10 setpriv --pdeathsig KILL --reuid $uid --regid $gid --clear-groups \\
		--no-new-privs --inh-caps=-all --bounding-set=-all \\
		env -i PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin /bin/busybox sh -es
' <<'WORKER'
read -r _ _ state _ <&4 || exit 1
case \$state in Z|X|x) exit 1 ;; esac
exec 4<&-
exec /opt/trove/$(basename "$trove") workspace --hub /run/trove/hub.sock --data /work </dev/null
WORKER
EOF

cat >"$new_init" <<'EOF'
#!/sbin/openrc-run
description="Where models in Trove's chat run scripts"
supervisor=supervise-daemon
command=/usr/local/sbin/trove-workspace
log=/var/log/trove-workspace.log
record=/run/trove-workspace.worker
extra_commands="ready"

depend() {
	after localmount trove
}

# The supervisor lives through crashes. Look at its current worker, including
# the parent, so a respawn delay or a reused process number cannot pass.
worker_state() {
	read -r worker launcher born phase program 2>/dev/null <"$record" || return 1
	read -r _ stat 2>/dev/null <"/proc/$worker/stat" || return 1
	fields=${stat##*) }
	name=${stat%" $fields"}
	# shellcheck disable=SC2086 # state, parent, ... and start time at 20
	set -- $fields
	[ "${2:-}" = "$launcher" ] && [ "${20:-}" = "$born" ] || return 1
	case $1 in Z|X|x|T|t) return 1 ;; esac
	case $phase:$name in
		restoring:*|releasing:*|checking:*) echo "$phase" ;;
		'starting:(trove-ready)') echo ready ;;
		'starting:(trove-waiting)') echo waiting ;;
		"starting:($program)")
			# A rollback can also happen after setup, even by exec in the
			# same process. Only accept this worker's own announcement.
			if awk -v pid="$worker" '
				/^workspace worker / { ours = ($3 == pid); connected = 0 }
				/^workspace restarting$/ { connected = 0 }
				/^workspace ready$/ { connected = ours }
				END { exit !connected }
			' "$log" 2>/dev/null; then
				echo connected
			else
				echo unconfirmed
			fi
			;;
		starting:*) echo starting ;;
	esac
}

ready() {
	case $(worker_state) in
		ready) einfo "The workspace is ready"; return 0 ;;
		connected) einfo "The older worker connected to Trove. Check Chat for its current status."; return 0 ;;
		restoring) ewarn "Waiting for Trove to finish rollback. See /var/log/trove-update.log." ;;
		releasing) ewarn "Waiting for the previous workspace disk to detach." ;;
		checking) ewarn "Checking the disk and clearing temporary files. Let it finish." ;;
		waiting) ewarn "Waiting for Trove. The worker will keep trying." ;;
		unconfirmed) ewarn "Worker running. Some older versions never report a connection. Open Home and return to Chat to check." ;;
		starting) ewarn "The workspace is starting." ;;
		*) ewarn "No running workspace worker. See $log" ;;
	esac
	return 1
}

# Leave a long disk check or a worker retrying its connection under OpenRC's
# care. Neither is ready yet. A failed launch still has a bounded retry time.
wait_for_worker() {
	local setup=30 total=60 disk=300 hub=30 current previous=""
	while [ "$setup" -gt 0 ] && [ "$total" -gt 0 ]; do
		sleep 1
		current=$(worker_state) || current=
		case $current in
			ready|connected)
				case $previous in ready|connected) return 0 ;; esac
				;;
			restoring)
				# Let boot continue so the updater can do the restoration.
				ewarn "The workspace is waiting for Trove to finish rollback."
				return 0
				;;
			releasing|checking)
				# Give this launch its own time after the disk is ready.
				# Keep a limit across failed launches too.
				setup=30
				disk=$((disk - 1))
				if [ "$disk" -eq 0 ]; then
					ewarn "Still preparing the workspace disk. See $log"
					return 0
				fi
				;;
			waiting|unconfirmed)
				hub=$((hub - 1))
				if [ "$hub" -eq 0 ]; then
					ewarn "The worker is running. Still waiting for confirmation. See $log"
					return 0
				fi
				;;
			*)
				setup=$((setup - 1))
				total=$((total - 1))
				;;
		esac
		previous=$current
	done
	return 1
}

start() {
	ebegin "Starting the $RC_SVCNAME supervisor"
	checkpath -f -m 0600 -o root:root "$log" "$record" || return 1
	: >"$record" || return 1
	: >"$log" || return 1
	if supervise-daemon "$RC_SVCNAME" --start --retry SIGKILL/5 --respawn-delay 5 \
		--respawn-max "${respawn_max:-5}" --respawn-period "${respawn_period:-1800}" \
		--stdout "$log" --stderr "$log" "$command"; then
		if wait_for_worker; then
			eend 0
			return 0
		fi
		supervise-daemon "$RC_SVCNAME" --stop || ewarn "Could not stop the workspace supervisor"
	fi
	tail -10 "$log" >&2
	eend 1 "The workspace worker did not start. See $log"
}

stop_post() {
	rm -f "$record"
}
EOF
sh -n "$new_launcher"
sh -n "$new_init"
chmod 755 "$new_launcher" "$new_init"
# Getting the programs takes minutes. Check for a rollback before activation.
require_trove
mv -T "$new_launcher" /usr/local/sbin/trove-workspace
mv -T "$new_init" /etc/init.d/trove-workspace
rc-update add trove-workspace default >/dev/null
rm -f "$lock.stopping"
resume=no
workspace_service start || fail "it did not start: see above"
workspace_service ready || {
	if [ "$legacy" = yes ]; then
		fail "connection unconfirmed. Some older workers never report it. Open Home and return to Chat to check"
	fi
	fail "not ready yet. Check again with sudo rc-service trove-workspace ready or see /var/log/trove-workspace.log"
}
if [ "$legacy" = yes ]; then
	say "The older worker connected. Open Home and return to Chat to check its current status."
	exit 0
fi
say "ready: $(du -sh "$root" 2>/dev/null | cut -f1) of programs, and $gb GB for files"
say "open a new chat in Trove and ask for something that needs a script or a file"
