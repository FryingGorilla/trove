#!/bin/sh
# Draws build/bootanimation.zip: Trove's chest, breathing while the tablet starts.
set -eu
cd "$(dirname "$0")/.."
back='#0f0f10'
work=$(mktemp -d)
mkdir "$work/part0" "$work/part1"
frame() { # opacity, file
  magick -size 320x320 "xc:$back" \
    \( -size 1080x1080 xc:none -fill white -draw "scale 10,10 path 'M32,50c0,-10 7,-16 22,-16s22,6 22,16v2H32z'" \
      -draw "scale 10,10 path 'M32,56h17v6a5,5 0 0,0 10,0v-6h17v15a3,3 0 0,1 -3,3H35a3,3 0 0,1 -3,-3z'" \
      -draw "scale 10,10 path 'M51.5,55h5v7a2.5,2.5 0 0,1 -5,0z'" -resize 320x320 \
      -channel A -evaluate multiply "$1" +channel \) -composite -strip "PNG24:$2"
}
# In, then between full and half for as long as it takes.
for i in 0 1 2 3 4 5 6 7; do
  frame "$(awk "BEGIN { print $i / 7 }")" "$work/part0/0$i.png" &
done
i=0
while [ $i -lt 30 ]; do
  frame "$(awk "BEGIN { print 0.75 + 0.25 * cos($i / 30 * 6.28319) }")" "$work/part1/$(printf %02d $i).png" &
  i=$((i + 1))
done
wait
printf '320 320 15\nc 1 0 part0 %s\nc 0 0 part1 %s\n' "$back" "$back" >"$work/desc.txt"
out=$PWD/build/bootanimation.zip
rm -f "$out"
# Android reads it straight from the file: nothing in it may be compressed.
(cd "$work" && zip -q -0 -X -r "$out" desc.txt part0 part1)
find "$work" -type f -delete
rmdir "$work/part0" "$work/part1" "$work"
echo "built $out ($(du -k "$out" | cut -f1) KB)"
