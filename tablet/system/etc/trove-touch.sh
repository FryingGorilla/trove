# The M9 comes with one of two touch chips.
for switch in /sys/bus/spi/devices/spi2.0/ili_gesture_mode /sys/bus/spi/devices/spi2.0/fts_gesture_mode; do
  [ -e "$switch" ] || continue
  echo 1 > "$switch"
  log -t Trove "double tap: $(cat "$switch" 2>&1)"
done
