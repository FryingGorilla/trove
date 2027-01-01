#!/bin/sh
# Builds build/trove-tablet.apk: the app and, beside it, the program that joins
# your tailnet. Run inside `nix develop path:./tablet`.
#
# It is signed with Android's public test key, like the system image it goes
# into: that is what makes it part of the system there.
set -eu
cd "$(dirname "$0")/.."
: "${ANDROID_HOME:?run this inside: nix develop path:./tablet}"
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | tail -1)
jar=$(ls "$ANDROID_HOME"/platforms/*/android.jar | tail -1)
out=$PWD/build
keys=$out/keys
mkdir -p "$out/gen" "$out/classes" "$out/dex" "$keys" "$out/lib/arm64-v8a"
find "$out/lib" -name libnet.so -delete

(
  cd net
  export CGO_ENABLED=0 GOTOOLCHAIN=local
  tags=$(./tags.sh)
  GOOS=android GOARCH=arm64 go build -trimpath -ldflags '-s -w' -tags "$tags" -o "$out/lib/arm64-v8a/libnet.so" .
  # For trying it out in an emulator.
  if [ -n "${EMULATOR:-}" ]; then
    mkdir -p "$out/lib/x86_64"
    GOOS=linux GOARCH=amd64 go build -trimpath -ldflags '-s -w' -tags "$tags" -o "$out/lib/x86_64/libnet.so" .
  fi
)

# The key is public, but it has to be the right one.
source=https://android.googlesource.com/platform/build/+/refs/tags/android-14.0.0_r29/target/product/security
for file in platform.pk8 platform.x509.pem; do
  [ -s "$keys/$file" ] || curl -fsSL "$source/$file?format=TEXT" | base64 -d >"$keys/$file"
done
sha256sum -c --quiet app/keys.sha256

find "$out/gen" "$out/classes" "$out/dex" -type f -delete
"$tools/aapt2" compile --dir app/res -o "$out/res.zip"
# DEBUG=1 lets adb look inside the app (run-as, and the page with Chrome's tools).
# Each build counts as newer than those before, or a new system would keep an old app.
"$tools/aapt2" link ${DEBUG:+--debug-mode} --version-code "$(($(date +%s) / 60))" -o "$out/unaligned.apk" -I "$jar" --manifest app/AndroidManifest.xml --java "$out/gen" "$out/res.zip"
find app/src "$out/gen" -name '*.java' >"$out/sources"
javac -source 17 -target 17 -Xlint:all,-options,-serial,-this-escape -classpath "$jar" -d "$out/classes" @"$out/sources"
# shellcheck disable=SC2046 # class names have no spaces
"$tools/d8" --release --lib "$jar" --min-api 31 --output "$out/dex" $(find "$out/classes" -name '*.class')
(cd "$out/dex" && zip -q -X ../unaligned.apk classes.dex)
(cd "$out" && zip -q -X -r unaligned.apk lib)
"$tools/zipalign" -f -p 4 "$out/unaligned.apk" "$out/aligned.apk"
"$tools/apksigner" sign --key "$keys/platform.pk8" --cert "$keys/platform.x509.pem" --out "$out/trove-tablet.apk" "$out/aligned.apk"
rm "$out/aligned.apk" "$out/unaligned.apk" "$out/res.zip"
echo "built $out/trove-tablet.apk ($(du -k "$out/trove-tablet.apk" | cut -f1) KB)"
