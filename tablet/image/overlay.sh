#!/bin/sh
# Builds build/overlay.apk and build/keyboard.apk, which change settings inside
# Android and its keyboard. Run inside `nix develop path:./tablet`, after
# app/build.sh made the keys.
set -eu
cd "$(dirname "$0")/.."
: "${ANDROID_HOME:?run this inside: nix develop path:./tablet}"
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | tail -1)
jar=$(ls "$ANDROID_HOME"/platforms/*/android.jar | tail -1)
for name in overlay keyboard; do
  out=build/$name
  "$tools/aapt2" compile --dir "image/$name/res" -o "$out.zip"
  "$tools/aapt2" link -I "$jar" --manifest "image/$name/AndroidManifest.xml" -o "$out.raw.apk" "$out.zip"
  "$tools/zipalign" -f -p 4 "$out.raw.apk" "$out.aligned.apk"
  "$tools/apksigner" sign --v4-signing-enabled false --key build/keys/platform.pk8 --cert build/keys/platform.x509.pem \
    --out "$out.apk" "$out.aligned.apk"
  rm "$out.zip" "$out.raw.apk" "$out.aligned.apk"
done
echo "built $PWD/build/overlay.apk and keyboard.apk"
