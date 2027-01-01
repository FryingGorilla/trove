# What install.sh and back.sh share: finding the tablet, and talking to it.
# shellcheck shell=bash
MODEL=TB310FU
POLL=${POLL:-1}

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
you() { printf '\n\033[1;33m  ON THE TABLET: %s\033[0m\n' "$*"; }
die() {
  printf '\n\033[1;31m%s\033[0m\n' "$*" >&2
  exit 1
}
# A path as it was given, from the folder the script was started in.
here() { case "$1" in /*) echo "$1" ;; *) echo "${from:?}/$1" ;; esac; }

# begin NAME TOOL...: where this writes, and whether it can.
begin() {
  out=${OUT:-$PWD/build}
  log=$out/$1.log
  shift
  mkdir -p "$out"
  : >"$log"
  local tool
  for tool in "$@"; do command -v "$tool" >/dev/null || die "$tool is missing: run this inside nix develop path:./tablet"; done
}

serial='' # in Android
who=()    # in fastboot
android() { timeout 20 adb -s "$serial" shell "$@" 2>/dev/null </dev/null | tr -d '\r'; }
fb() {
  echo "+ fastboot $*" >>"$log"
  timeout "${LIMIT:-60}" fastboot "${who[@]}" "$@" >>"$log" 2>&1 </dev/null
}
var() { timeout 4 fastboot "${who[@]}" getvar "$1" 2>&1 </dev/null | tr -d '\r' | sed -n "s/^$1: *//p" | head -1; }

# Only ever this kind of tablet, also with other devices connected.
in_android() {
  local one
  for one in $(timeout 20 adb devices </dev/null | awk '$2 == "device" { print $1 }'); do
    serial=$one
    [ "$(android getprop ro.product.vendor.model)" != "$MODEL" ] || return 0
  done
  return 1
}
is_tablet() { case "$(var product)" in *t6100a* | *"$MODEL"*) ;; *) return 1 ;; esac; }
in_fastboot() {
  local one listed
  listed=$(timeout 5 fastboot devices 2>/dev/null </dev/null | awk '{ print $1 }')
  for one in $listed; do
    who=(-s "$one")
    ! is_tablet || return 0
  done
  # It is often missing from that list, and answers all the same.
  who=()
  [ -z "$listed" ] && is_tablet
}
in_bootloader() { in_fastboot && [ "$(var is-userspace)" != yes ] && [ -n "$(var current-slot)" ]; }
in_flasher() { in_fastboot && [ "$(var is-userspace)" = yes ]; }
in_slot() { in_flasher && [ "$(var current-slot)" = "$slot" ]; }

# wait_for SECONDS WHAT COMMAND...
wait_for() {
  local until=$((SECONDS + $1)) what=$2
  shift 2
  while ! "$@"; do
    [ $SECONDS -lt $until ] || die "$what did not happen. What was said is in $log"
    sleep "$POLL"
  done
}

# Asks before anything is erased, unless that is settled.
agree() {
  [ "$1" != --yes ] || return 0
  local answer
  printf '\nEverything on this tablet is erased. Type "erase" to go on: '
  read -r answer
  [ "$answer" = erase ] || die "Nothing was changed."
}

charged() {
  local level
  level=$(android dumpsys battery | sed -n 's/^ *level: //p')
  [ "${level:-0}" -ge 15 ] || die "The battery is at ${level:-?} %: let it charge to 15 % first."
}

# From wherever it is into the bootloader. The system there is in one of two
# slots; which one is kept in a file, because the tablet may forget it (below).
to_bootloader() {
  slot=''
  if [ "$state" = android ]; then
    slot=$(android getprop ro.boot.slot_suffix)
    timeout 20 adb -s "$serial" reboot bootloader </dev/null || die "The tablet did not restart."
  elif [ "$state" = flasher ]; then
    fb reboot bootloader || die "The tablet did not restart."
  fi
  wait_for 90 "Reaching the bootloader" in_bootloader
  echo "+ getvar all" >>"$log"
  timeout 30 fastboot "${who[@]}" getvar all >>"$log" 2>&1 </dev/null || true
  [ -n "$slot" ] || slot=$(cat "$out/slot" 2>/dev/null || var current-slot)
  slot=${slot#_}
  case "$slot" in a | b) ;; *) die "The tablet does not say which slot it uses ($slot)." ;; esac
  echo "$slot" >"$out/slot"
}

find_tablet() {
  if in_android; then state=android; elif in_flasher; then state=flasher; elif in_bootloader; then state=bootloader; else
    die "No $MODEL is connected. Is the cable in, USB debugging on, and this computer allowed?"
  fi
  echo "   found, in: $state"
}

# Into the part that writes systems. On the way there this tablet's bootloader
# forgets which slot is in use and starts the first one, where an old version is
# listed. Once set again from there, the slot stays.
to_flasher() {
  fb reboot fastboot || die "The tablet did not restart."
  wait_for 120 "Reaching the part that writes systems" in_flasher
  if [ "$(var current-slot)" != "$slot" ]; then
    fb set_active "$slot" || die "The tablet does not go back to slot $slot, see $log"
    "${AGAIN:-./again.py}" "${who[@]:1}" >>"$log" 2>&1 || die "The tablet did not restart, see $log"
    wait_for 120 "Reaching it in slot $slot" in_slot
  fi
  local update
  update=$(var snapshot-update-status)
  case "$update" in
    none | '') ;;
    *) die "An update of Lenovo's is half done ($update). \"fastboot reboot\", let it finish, and start again." ;;
  esac
  [ "$(var "is-logical:system_$slot")" = yes ] || die "system_$slot is not where it should be."
}

# The keys to the data are kept in md_udc on this tablet: with old ones a new
# system would not start.
erase_data() {
  local part
  for part in userdata md_udc metadata; do LIMIT=120 fb erase $part || die "$part was not erased, see $log"; done
}
