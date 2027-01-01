#!/bin/sh
# Builds build/trove.apk with the Android SDK's own tools: no Gradle, and nothing
# is downloaded. Run inside `nix develop path:./android`.
set -eu
cd "$(dirname "$0")"
: "${ANDROID_HOME:?run this inside: nix develop path:./android}"
tools=$ANDROID_HOME/build-tools/36.0.0
jar=$ANDROID_HOME/platforms/android-36/android.jar
out=build

rm -rf "$out"
mkdir -p "$out/gen" "$out/classes" "$out/dex"

"$tools/aapt2" compile --dir res -o "$out/res.zip"
"$tools/aapt2" link -o "$out/unaligned.apk" -I "$jar" --manifest AndroidManifest.xml \
  --java "$out/gen" "$out/res.zip"
find src "$out/gen" -name '*.java' >"$out/sources"
javac -source 17 -target 17 -Xlint:-options -classpath "$jar" -d "$out/classes" @"$out/sources"
# shellcheck disable=SC2046 # class names have no spaces
"$tools/d8" --release --lib "$jar" --min-api 26 --output "$out/dex" $(find "$out/classes" -name '*.class')
(cd "$out/dex" && zip -q -X ../unaligned.apk classes.dex)
"$tools/zipalign" -f 4 "$out/unaligned.apk" "$out/aligned.apk"

# Updates install only over an app signed with the same key, so it is kept
# outside the project. Keep a copy of it. Not under ~/.config: where a system
# starts afresh at each boot, that is often not kept.
key=${TROVE_KEYSTORE:-${XDG_DATA_HOME:-$HOME/.local/share}/trove/android.keystore}
pass=${TROVE_KEYPASS:-android}
if [ ! -f "$key" ]; then
  mkdir -p "$(dirname "$key")"
  keytool -genkeypair -keystore "$key" -storepass "$pass" -keypass "$pass" -alias trove \
    -keyalg RSA -keysize 2048 -validity 10000 -dname CN=Trove
fi
"$tools/apksigner" sign --ks "$key" --ks-pass "pass:$pass" --out "$out/trove.apk" "$out/aligned.apk"
rm "$out/aligned.apk" "$out/unaligned.apk"
echo "built $PWD/$out/trove.apk ($(du -k "$out/trove.apk" | cut -f1) KB)"
