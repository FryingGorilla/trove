# Trove for Android

A small app (about 70 KB, no libraries) around your Trove server:

- the whole web interface, with file uploads, downloads, microphone and camera;
- five widgets: **Today** (lessons, events and timed tasks), **Tasks** (tick them
  off, add more), **Habits** (one tap each), **Glance** (weather, what is next,
  what waits) and a **Quick add** button;
- "Share → Add to Trove" from any app, and a launcher shortcut for quick add;
- optionally, the notifications of apps you pick (Discord, Snapchat, Messenger,
  Telegram, mail…) copied into Trove's inbox. It only reads them.

Changes made while offline wait on the phone and are sent later. Android 8 or
newer; colours follow your wallpaper on Android 12 and newer.

## Build and install

```sh
nix develop path:./android -c ./android/build.sh     # android/build/trove.apk
```

Copy the APK to the phone and open it, or `adb install -r android/build/trove.apk`.
Then: enter the server's address, sign in, and in **Settings → General → This
phone** add widgets and pick the apps for the inbox. Tailscale must be on.

The signing key is made on the first build at `~/.local/share/trove/android.keystore`.
Keep a copy: an update only installs over an app signed with the same key.

## Trying it in an emulator

```sh
nix develop path:./android#emulator
echo no | avdmanager create avd -n trove -k "system-images;android-35;default;x86_64"
$ANDROID_HOME/emulator/emulator -avd trove &
adb reverse tcp:8123 tcp:8123        # the app may use http only for 127.0.0.1
adb install -r android/build/trove.apk
```

The SDK's licence is accepted for you in `flake.nix`; read it if that matters.

## Not there yet

- Reminders: the web version pushes them, the app does not yet.
- Widgets do not show events of followed calendar links (only Trove's own,
  Google's and school lessons).
- Messages arrive as their notifications say them: a muted chat sends none.
