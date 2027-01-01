# Trove for a tablet

A system for a Lenovo Tab M9 (TB310FU) with nothing on it but Trove: turn it on,
draw your pattern, and Trove is there. It is a generic Android 14 without what
Trove does not need, and one app (`app/`) that is the lock screen, the home
screen and the few settings a tablet needs.

- **Dark is asleep.** Trove's page stops when the screen goes dark, and two
  minutes later Wi-Fi goes off too. It catches up when you turn it on. Nothing
  rings.
- **Two taps wake it.** The touch chip listens for them by itself. If the screen
  went dark on its own within the last 20 seconds, no pattern is asked.
- **Anywhere with Wi-Fi.** Tailscale is built into the app (`net/`, the same
  code as Tailscale's own). The tablet is let into your tailnet once and finds
  Trove by itself.
- **The pattern** also unlocks the encrypted storage after a restart. Trove
  itself asks for your password once in 90 days.
- **The line at the top** opens the tablet's settings: brightness, volume,
  Wi-Fi, turning, a new pattern, off and restart. A swipe in from the side goes
  back. Files from Trove (pictures, PDF, text, sound, film) and links open over
  it.
- Left out on purpose: an app store, other apps, a browser of its own, updates
  by themselves. Updating means building a new image; see "A new version".

## Build

You need a generic image by Andy Yan, `lineage-21.0-…-arm64_bvN.img.gz` from
<https://sourceforge.net/projects/andyyan-gsi/files/lineage-21-pre-qpr2-td/>, unpacked with
`gzip -d`, and Google's file for starting such images,
<https://dl.google.com/developers/android/qt/images/gsi/vbmeta.img>.

```sh
nix develop path:./tablet
cd tablet
app/build.sh                                     # the app
image/overlay.sh && image/bootanimation.sh       # Android's settings, the start picture
image/build.py generic.img build/system.img      # the system, about 1.5 GB
image/check.py build/system.img
```

`image/remove.txt` lists what is taken out, and why. The image lets only this
computer in over USB (`~/.android/adbkey.pub`) and has its time zone. Everything
is signed with Android's public test key, as the generic image is: whoever can
install apps over USB could replace Trove's, which is why only this computer may.

## Install

**This erases the tablet.** On it, switch on USB debugging (tap Settings → About
tablet → Build number seven times, then Developer options), connect the cable
and allow this computer. Then:

```sh
./install.sh build/system.img vbmeta.img
```

It says what to press: once to allow the unlocking, once to confirm it. After
about five minutes you choose your Wi-Fi, let the tablet into your tailnet, type
Trove's password once and draw a pattern twice. Should the script stop, start it
again; it goes on from where the tablet is.

From then on the tablet shows a warning about its unlocked bootloader at every
start, and starts by itself after a few seconds.

Tailscale forgets a machine after 180 days unless you switch off its key expiry
in the [admin page](https://login.tailscale.com/admin/machines). Otherwise the
tablet shows its code again then.

### When it does not unlock

Some of these tablets answer `Unlock failed`. `unlock.sh` does the same through
MediaTek's service mode, with [mtkclient](https://github.com/bkerler/mtkclient).
It needs Lenovo's package for the TB310FU (see below) and one command as root:

```sh
sudo ./unlock-usb.sh
nix develop path:.#unlock -c ./unlock.sh FIRMWARE/image
```

### When it does not start

The first start takes a few minutes, with a black screen in between. After ten,
hold the power button until it turns off. Power and volume up together bring a
menu, where volume down chooses fastboot; the script can start again from there.

- Stays on Lenovo's logo: use Google's `vbmeta.img` unchanged, not Lenovo's.
- Trove's picture stays for ever: build with `--whole`, which takes nothing out,
  and install that with `--whole`. If it starts, `remove.txt` goes too far.
- "dm-verity corruption" and a wait for the power button: `fastboot oem cdms`.

## The way back

Lenovo's packages are at
<https://mirrors.lolinet.com/firmware/lenowow/2022/Tab_M9/> (TB310FU, `ROW`).
Unpack one and:

```sh
./back.sh FIRMWARE/image
```

This erases the tablet as well; Lenovo's updater then brings the newest version.
Leave the bootloader unlocked: locking it with anything unusual on the tablet
makes it unusable.

## A new version

Of the app only: `app/build.sh`, then `adb install -r build/trove-tablet.apk`.
Your sign-ins and pattern stay. Of everything: build the image and, with the
tablet connected, `adb reboot fastboot` and `fastboot flash system
build/system.img`, then `fastboot reboot`. Without erasing, all stays as it was.

## Other tablets

The app runs on any Android 12 or newer as an ordinary home screen: `adb install`
it and choose it as the home app. The image is made for this one: `remove.txt`
keeps only the libraries for drivers made for Android 12 (`getprop
ro.vndk.version` says 31), `image/overlay` has its brightness and headphone
settings, and `common.sh` its name.

## Trying it without a tablet

`EMULATOR=1 app/build.sh` adds what an emulator needs. `DEBUG=1` lets adb look
into the app. `adb shell setprop debug.trove.net "-v -control URL"` uses another
control server (such as [headscale](https://headscale.net)) in debug systems.
