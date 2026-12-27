#!/usr/bin/env bash
# Write the images from build.sh to the S7 edge from recovery mode, over adb.
# ERASES all data on the phone. (heimdall failed to upload the root image.)
#
# First boot the phone into recovery: hold Power + Home + Volume Up.
# In LineageOS recovery, also choose Advanced > Enable ADB.
set -euo pipefail
work=$HOME/.local/share/trove-s7
boot=$work/out/boot.img
sparse=$work/out/samsung-hero2lte.img
[ -f "$boot" ] && [ -f "$sparse" ] || { echo "Images missing: run build.sh first" >&2; exit 1; }

adb=$(nix build --no-link --print-out-paths nixpkgs#android-tools | tail -1)/bin/adb
sh_() { "$adb" shell "$@" </dev/null | tr -d '\r'; }

echo "Waiting for the phone in recovery..."
for _ in $(seq 180); do
  [ "$("$adb" get-state 2>/dev/null || true)" = recovery ] && break
  sleep 5
done
[ "$("$adb" get-state 2>/dev/null || true)" = recovery ] || { echo "No phone in recovery" >&2; exit 1; }

"$adb" root >/dev/null 2>&1 || true
sleep 3
[ "$(sh_ id -u)" = 0 ] || { echo "No root shell in recovery" >&2; exit 1; }
device=$(sh_ getprop ro.product.device)
case $device in *hero2lte*) ;; *) echo "Unexpected device '$device'" >&2; exit 1 ;; esac

part() {
  sh_ "for d in /dev/block/platform/*/by-name /dev/block/platform/*/*/by-name /dev/block/by-name; do
         [ -e \$d/$1 ] && { readlink -f \$d/$1; break; }
       done"
}
userdata=$(part USERDATA)
system=$(part SYSTEM)
bootpart=$(part BOOT)
[ -n "$userdata" ] && [ -n "$system" ] && [ -n "$bootpart" ] || { echo "Partitions not found" >&2; exit 1; }

python3 -I "$(dirname "$0")/split.py" # makes bootfs.img and rootfs.img
piece=$work/piece

# Keep the current boot partition, to get back to LineageOS
[ -f "$work/lineage-boot.img" ] || "$adb" exec-out "cat $bootpart" >"$work/lineage-boot.img"

sh_ "umount /sdcard 2>/dev/null; umount /data 2>/dev/null; umount /system 2>/dev/null; true"
if sh_ cat /proc/mounts | grep -q "^$userdata \|^$system \| /data "; then
  echo "A partition to be written is still mounted" >&2
  exit 1
fi

write() { # image partition
  local size want got
  size=$(stat -c %s "$1")
  [ "$size" -le "$(sh_ blockdev --getsize64 "$2")" ] || { echo "$1 does not fit $2" >&2; exit 1; }
  echo "Writing $1 ($size bytes) to $2"
  # In pieces through the phone's RAM: piping into dd over adb cut off the end
  local i=0
  while [ $((i * 128 * 1048576)) -lt "$size" ]; do
    dd if="$1" of="$piece" bs=1048576 skip=$((i * 128)) count=128 status=none
    "$adb" push "$piece" /tmp/piece >/dev/null
    sh_ "dd if=/tmp/piece of=$2 bs=1048576 seek=$((i * 128)) 2>/dev/null && rm /tmp/piece && echo ok" | grep -qx ok ||
      { echo "Writing piece $i to $2 failed" >&2; exit 1; }
    i=$((i + 1))
  done
  sh_ "sync; echo 3 > /proc/sys/vm/drop_caches"
  want=$(sha256sum "$1" | cut -d' ' -f1)
  got=$(sh_ "head -c $size $2 | sha256sum" | cut -d' ' -f1)
  [ "$want" = "$got" ] || { echo "Verification failed for $2" >&2; exit 1; }
  echo "Verified $2"
}
write "$work/bootfs.img" "$system"
write "$work/rootfs.img" "$userdata"
write "$boot" "$bootpart" # last, so a failure above leaves the phone bootable

rm -f "$work/bootfs.img" "$work/rootfs.img" "$piece"
"$adb" reboot
echo "Done. The phone is rebooting into postmarketOS."
