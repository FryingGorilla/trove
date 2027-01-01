#!/usr/bin/env bash
# For a Tab M9 that refuses to be unlocked by fastboot ("Unlock failed"): does
# the same through MediaTek's service mode, which erases your data too.
#
#   nix develop path:.#unlock -c ./unlock.sh FIRMWARE/image
#
# FIRMWARE is Lenovo's package for the TB310FU, unpacked. The tablet is on,
# connected, with USB debugging on and OEM unlocking allowed. Afterwards start
# install.sh.
set -euo pipefail
from=$PWD
cd "$(dirname "$0")"
# shellcheck source-path=SCRIPTDIR
. ./common.sh

[ $# -ge 1 ] || die "usage: ./unlock.sh FIRMWARE/image"
firmware=$(here "$1")
begin unlock adb mtk
loader=()
for name in preloader_t6100a_wifi.bin DA_BR_SWSEC_2208_t6100a_wifi.bin auth_sv5_t6100a_wifi.auth; do
  [ -s "$firmware/$name" ] || die "there is no $firmware/$name"
  loader+=("$firmware/$name")
done
# The service mode is another USB device, closed to everybody but root.
[ -e "${RULE:-/run/udev/rules.d/60-trove-tablet.rules}" ] || die "First let this computer talk to the service mode (until it restarts):
  sudo $PWD/unlock-usb.sh"
in_android || die "No $MODEL is connected and on."
slot=$(android getprop ro.boot.slot_suffix)
case "$slot" in _a | _b) ;; *) die "The tablet does not say which slot it uses ($slot)." ;; esac

# What only this one tablet has (addresses, calibration), and how it starts now.
kept=$out/kept-$(date +%Y%m%d-%H%M%S)
mkdir -p "$kept"
parts=(proinfo nvram nvdata nvcfg protect1 protect2 persist frp seccfg
  "boot$slot" "vendor_boot$slot" "dtbo$slot" "vbmeta$slot" "vbmeta_system$slot" "vbmeta_vendor$slot")
names=$(IFS=,; echo "${parts[*]}")
files=$(printf "$kept/%s.img," "${parts[@]}")
steps="r $names ${files%,};e metadata,userdata,md_udc;da seccfg unlock;reset"

attempt() {
  say "Waiting for the service mode; the tablet restarts by itself now."
  (
    sleep "${CATCH:-4}"
    timeout 20 adb -s "$serial" reboot </dev/null 2>/dev/null ||
      you "turn it off, then hold both volume keys while you plug the cable in"
  ) &
  timeout 400 mtk "$@" multi "$steps" 2>&1 | tee -a "$log"
  grep -aqi "successfully wrote seccfg" "$log"
}

attempt || {
  echo "Once more, with Lenovo's own loader."
  attempt --preloader "${loader[0]}" --loader "${loader[1]}" --auth "${loader[2]}"
} || die "It did not unlock. What was said is in $log"
say "Unlocked. The tablet's own parts are kept in $kept. Now ./install.sh."
