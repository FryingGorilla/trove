#!/usr/bin/env bash
# Puts Lenovo's own system back, which erases the tablet.
#
#   ./back.sh FIRMWARE/image [--yes]
#
# FIRMWARE is Lenovo's package for the TB310FU, unpacked. Afterwards Lenovo's
# updater brings the newest version. The tablet stays unlocked: do not lock it
# again, with anything unusual on it that makes it useless.
set -euo pipefail
from=$PWD
cd "$(dirname "$0")"
# shellcheck source-path=SCRIPTDIR
. ./common.sh

[ $# -ge 1 ] || die "usage: ./back.sh FIRMWARE/image [--yes]"
firmware=$(here "$1") agreed=${2:-}
begin back adb fastboot simg2img lpunpack

say "1. Unpacking Lenovo's system"
small=(boot dtbo vbmeta vbmeta_system vbmeta_vendor) big=(vendor product system)
for part in "${small[@]}" super; do [ -s "$firmware/$part.img" ] || die "there is no $firmware/$part.img"; done
parts=$out/lenovo
if [ ! -e "$parts/complete" ]; then
  rm -rf "$parts"
  mkdir -p "$parts"
  simg2img "$firmware/super.img" "$parts/super.raw" >>"$log" 2>&1 || die "super.img could not be read, see $log"
  wanted=()
  for part in "${big[@]}"; do wanted+=(-p "${part}_a"); done
  lpunpack "${wanted[@]}" "$parts/super.raw" "$parts" >>"$log" 2>&1 || true
  rm -f "$parts/super.raw"
  for part in "${big[@]}"; do [ -s "$parts/${part}_a.img" ] || die "$part is not in super.img, see $log"; done
  touch "$parts/complete"
fi
echo "   ready"

say "2. Finding the tablet"
find_tablet
[ "$state" != android ] || charged
agree "$agreed"
to_bootloader
[ "$(var unlocked)" = yes ] || die "The tablet is locked, so nothing can be written."

say "3. Writing Lenovo's system (about five minutes)"
to_flasher
for part in "${big[@]}"; do
  LIMIT=1200 fb flash "${part}_$slot" "$parts/${part}_a.img" || die "$part was not written, see $log
Start this again; until then the tablet does not start."
  echo "   $part"
done
for part in "${small[@]}"; do fb flash "${part}_$slot" "$firmware/$part.img" || die "$part was not written, see $log"; done
erase_data
fb reboot || die "The tablet did not restart."
say "Lenovo's system is back. Its first start takes a few minutes."
