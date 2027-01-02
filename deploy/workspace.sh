#!/bin/sh
# A workspace for Trove's chat, on the server: a small Linux of its own, where a
# model runs scripts and makes files without asking you each time.
#
#   sudo sh trove-app/workspace.sh           # makes it, or brings it up to date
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
stop() {
	[ -x /etc/init.d/trove-workspace ] || return 0
	rc-service trove-workspace stop >/dev/null || fail "could not stop the old workspace"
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
"$trove" --help 2>&1 | grep -q "trove workspace" ||
	fail "this needs a newer Trove: wait until it has updated itself, and run this again"

if ! id "$user" >/dev/null 2>&1; then
	addgroup -S "$user" 2>/dev/null || true
	adduser -S -D -H -h /work/home -s /sbin/nologin -G "$user" "$user"
fi
uid=$(id -u "$user")
gid=$(id -g "$user")

stop
umask 022
install -d -m 0711 "$dir"
install -d -m 0755 "$root" "$root/etc/apk/keys"
cp /etc/apk/keys/alpine-devel@* "$root/etc/apk/keys/"
printf '%s\n' "$alpine/main" "$alpine/community" >"$root/etc/apk/repositories"

in_there() { apk --root "$root" --no-cache --no-progress "$@"; }
say "getting the programs (a few hundred MB, some minutes)"
in_there --initdb add -q alpine-baselayout busybox musl-utils setpriv bash coreutils findutils \
	grep sed gawk diffutils patch file less tar gzip bzip2 xz zstd zip unzip curl wget \
	ca-certificates tzdata python3 py3-pip font-dejavu font-liberation
in_there upgrade -q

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
echo "Alpine Linux on $(apk --print-arch) with bash, curl, python3 and pip ($(there "$libraries")), $(there "$programs")" \
	>"$root/etc/trove-workspace"

install -d "$root/work" "$root/old" "$root/opt/trove" "$root/run/trove" "$root/dev" "$root/proc" "$root/tmp"
sed -i "/^work:/d" "$root/etc/passwd" "$root/etc/group"
echo "work:x:$uid:$gid::/work/home:/bin/bash" >>"$root/etc/passwd"
echo "work:x:$gid:" >>"$root/etc/group"
printf '127.0.0.1 localhost workspace\n::1 localhost\n' >"$root/etc/hosts"
: >"$root/etc/resolv.conf"
cp -L /etc/localtime "$root/etc/localtime" 2>/dev/null || true
# Nothing in there may start as another user.
find "$root" -xdev -type f -perm /6000 -exec chmod ug-s {} +

# The host sets the parent-death signal before setup. The copy inside sets it
# again after changing user, which clears it.
setpriv --help 2>&1 | grep -q pdeathsig || apk add -q setpriv
if [ ! -f "$dir/disk.img" ]; then
	command -v mkfs.ext4 >/dev/null || apk add -q e2fsprogs
	truncate -s "${gb}G" "$dir/disk.new"
	# Only what kernels of any age can read.
	mkfs.ext4 -q -F -m 0 -O none,has_journal,ext_attr,dir_index,filetype,extent,sparse_super,large_file,huge_file,dir_nlink,extra_isize \
		"$dir/disk.new"
	mv "$dir/disk.new" "$dir/disk.img"
fi
chmod 600 "$dir/disk.img"
# Where Trove listens for it.
install -d -m 0711 -o "$owner" -g "$owner" "$data/workspace"

install -d /usr/local/sbin
cat >/usr/local/sbin/trove-workspace <<EOF
#!/bin/sh
# Installed by workspace.sh. Root only for as long as it takes to close the place
# off; what then starts in it is an ordinary user for good.
set -eu
root=$root
if [ "\${1:-}" != closed ]; then
	# Two at once would spoil the disk: an earlier one goes first.
	pkill -KILL -u $uid || true
	for _ in 1 2 3 4 5 6 7 8 9 10; do
		busybox losetup -a | grep -qF $dir/disk.img || break
		sleep 1
	done
	! busybox losetup -a | grep -qF $dir/disk.img || { echo "the disk is still in use"; exit 1; }
	# util-linux --kill-child needs pidfd_open. Keep an open file on the
	# original parent instead: even if its number is reused, this file dies
	# with it. Check after each setpriv in case it died before the signal
	# was armed. Killing PID 1 takes the whole new PID namespace with it.
	exec 3</proc/\$\$/stat 4</proc/\$\$/stat
	exec busybox unshare -m -p -n -u -i -f --propagation private \\
		setpriv --pdeathsig KILL "\$0" closed
fi
[ "\$\$" = 1 ] || { echo "no private PID namespace"; exit 1; }
read -r _ _ state _ <&3 || exit 1
case \$state in Z|X|x) exit 1 ;; esac
exec 3<&-
hostname workspace
busybox ip link set lo up
e2fsck -p $dir/disk.img || [ "\$?" = 1 ]
# BusyBox uses the original mount and loop interfaces even on new Alpine.
mount() { busybox mount "\$@"; }
mount --bind "\$root" "\$root"
mount -t ext4 -o loop,discard,noatime,nosuid,nodev $dir/disk.img "\$root/work"
rm -rf "\$root/work/tmp"
install -d -m 0700 -o $uid -g $gid "\$root/work" "\$root/work/tmp" "\$root/work/home" "\$root/work/chats"
mount --bind "\$root/work/tmp" "\$root/tmp"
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
chmod 755 /usr/local/sbin/trove-workspace

cat >/etc/init.d/trove-workspace <<'EOF'
#!/sbin/openrc-run
description="Where models in Trove's chat run scripts"
supervisor=supervise-daemon
command=/usr/local/sbin/trove-workspace
log=/var/log/trove-workspace.log

depend() {
	after localmount trove
}

# The supervisor starts even if the command fails. Wait for the worker's
# first call to Trove before telling OpenRC that the service is up.
start() {
	ebegin "Starting $RC_SVCNAME"
	: >"$log" || return 1
	if supervise-daemon "$RC_SVCNAME" --start --retry SIGKILL/5 --respawn-delay 5 \
		--respawn-max "${respawn_max:-5}" --respawn-period "${respawn_period:-1800}" \
		--stdout "$log" --stderr "$log" "$command"; then
		for _ in $(seq 1 30); do
			sleep 1
			if grep -qx 'workspace ready' "$log"; then
				eend 0
				return 0
			fi
		done
		supervise-daemon "$RC_SVCNAME" --stop
	fi
	tail -10 "$log" >&2
	eend 1 "The workspace could not connect to Trove. See $log"
}
EOF
chmod 755 /etc/init.d/trove-workspace
rc-update add trove-workspace default >/dev/null
rc-service trove-workspace start || fail "it did not start: see above"
say "ready: $(du -sh "$root" 2>/dev/null | cut -f1) of programs, and $gb GB for files"
say "open a new chat in Trove and ask for something that needs a script or a file"
