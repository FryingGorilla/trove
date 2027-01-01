#!/usr/bin/env bash
# Puts Trove's system onto a Lenovo Tab M9 (TB310FU), which erases the tablet.
#
#   ./install.sh build/system.img build/vbmeta.img [--yes] [--whole]
#
# The tablet is connected by cable with USB debugging on. Should anything fail,
# start it again: it goes on from where the tablet is. What is touched: vbmeta
# and system of the slot in use, and your data. Everything else stays Lenovo's
# (see README.md, "The way back").
set -euo pipefail
from=$PWD
cd "$(dirname "$0")"
# shellcheck source-path=SCRIPTDIR
. ./common.sh

[ $# -ge 2 ] || die "usage: ./install.sh build/system.img build/vbmeta.img [--yes] [--whole]"
image=$(here "$1") given=$(here "$2") agreed='' whole=()
shift 2
for option in "$@"; do
  case "$option" in
    --yes) agreed=--yes ;;
    --whole) whole=(--whole) ;; # an image from which nothing was taken out
    *) die "unknown: $option" ;;
  esac
done
begin install adb fastboot python3

say "1. Checking what is to be installed"
[ -s "$image" ] || die "there is no $image"
./image/check.py "$image" "${whole[@]}" || die "this image is not right, nothing was changed"
python3 -I - "$given" "$out/vbmeta-used.img" <<'P' || die "$given is not right, nothing was changed"
# The tablet must not compare the new system with Lenovo's signatures: flag 2, a
# number at byte 120. Google's file has it and stays as it was signed.
import struct, sys
given, made = sys.argv[1:]
content = open(given, 'rb').read()
if content[:4] != b'AVB0':
    sys.exit(f'{given} is not a vbmeta image')
if not struct.unpack('>L', content[120:124])[0] & 2:
    content = content[:120] + struct.pack('>L', 3) + content[124:]
open(made, 'wb').write(content)
P
echo "   $(basename "$image") and $(basename "$given") are right"

say "2. Finding the tablet"
find_tablet
# The page with the switch opens once the tablet itself is unlocked.
shown=''
may_unlock() {
  [ "$(android getprop sys.oem_unlock_allowed)" != 1 ] || return 0
  if [ -z "$shown" ] && android dumpsys user | grep -q 'State: RUNNING_UNLOCKED'; then
    android am start -a android.settings.APPLICATION_DEVELOPMENT_SETTINGS >/dev/null
    shown=yes
  fi
  return 1
}
if [ "$state" = android ]; then
  charged
  agree "$agreed"
  if [ "$(android getprop ro.boot.flash.locked)" != 0 ] && ! may_unlock; then
    you "unlock it, switch on \"OEM unlocking\", give your pattern and tap Enable"
    wait_for "${SWITCH_LIMIT:-600}" "Switching on OEM unlocking" may_unlock
    echo "   it is on"
  fi
fi
to_bootloader

say "3. Unlocking"
if [ "$(var unlocked)" = yes ]; then
  echo "   it is unlocked already"
else
  you "press VOLUME UP when it asks about unlocking"
  LIMIT=300 fb flashing unlock || die "It did not unlock: $(grep -a FAILED "$log" | tail -1)
The other way is in README.md, \"When it does not unlock\"."
  wait_for 60 "Coming back after unlocking" in_bootloader
  [ "$(var unlocked)" = yes ] || die "The tablet still says that it is locked."
  echo "   unlocked"
fi

say "4. Writing the system (about two minutes)"
fb flash "vbmeta_$slot" "$out/vbmeta-used.img" || die "vbmeta was not written, see $log"
echo "   Lenovo's signatures are no longer asked for"
# Without this it may stop at every start, until the power button is pressed.
fb oem cdms || true
to_flasher
LIMIT=900 fb flash "system_$slot" "$image" || die "The system was not written, see $log
Start this again; until then the tablet does not start."
echo "   written"
erase_data
echo "   the old data is erased"

say "5. Starting"
fb reboot || die "The tablet did not restart."
echo "   The first start takes a few minutes. A warning about the unlocked bootloader is normal."
started() { in_android && [ "$(android getprop sys.boot_completed)" = 1 ]; }
wait_for "${BOOT_LIMIT:-600}" "The first start" started
[ "$(android getprop ro.trove.tablet)" = 1 ] || die "Another system started. See README.md, \"When it does not start\"."
say "Trove's system is running, after $((SECONDS / 60)) min $((SECONDS % 60)) s."
you "choose your Wi-Fi"

# The address to let the tablet into your tailnet is opened here as well.
address() {
  link=$(android 'uiautomator dump /data/local/tmp/ui.xml >/dev/null 2>&1; cat /data/local/tmp/ui.xml; rm -f /data/local/tmp/ui.xml' |
    grep -oE 'https://login\.tailscale\.com/a/[A-Za-z0-9]+' | head -1)
  [ -n "$link" ]
}
wait_for 1800 "Signing in to Tailscale" address
echo "   To let the tablet into your tailnet: $link"
if command -v xdg-open >/dev/null; then xdg-open "$link" >/dev/null 2>&1 || true; fi
you "then your Trove password, and a pattern to draw"
