#!/bin/sh
# Lets this computer's users talk to a tablet in MediaTek's service mode, until
# the next restart. Needs root: sudo ./unlock-usb.sh
set -eu
mkdir -p /run/udev/rules.d
echo 'SUBSYSTEM=="usb", ATTR{idVendor}=="0e8d", MODE="0666", ENV{ID_MM_DEVICE_IGNORE}="1"' >/run/udev/rules.d/60-trove-tablet.rules
udevadm control --reload
echo "done, until the next restart"
