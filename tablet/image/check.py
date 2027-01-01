#!/usr/bin/env -S python3 -I
"""Looks into a finished system image, before it goes onto a tablet.

    image/check.py build/system.img [--whole]
"""
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILD = HERE.parent / 'build'
FILE, ADB = 'u:object_r:system_file:s0', 'u:object_r:adb_keys_file:s0'
# What Android does not start without, or Trove's app uses.
NEEDED = '''
/system/framework/framework-res.apk /system/framework/services.jar /system/bin/init /system/bin/rw-system.sh
/system/etc/selinux/plat_sepolicy.cil /system/etc/vintf/manifest.xml /system/apex/com.android.runtime.apex
/system/apex/com.android.art.capex /system/apex/com.android.wifi.capex /system/app/KeyChain/KeyChain.apk
/system/priv-app/FusedLocation/FusedLocation.apk /system/priv-app/SettingsProvider/SettingsProvider.apk
/system/priv-app/Shell/Shell.apk /system/product/app/LatinIME/LatinIME.apk /system/product/app/webview/webview.apk
/system/priv-app/MediaProviderLegacy/MediaProviderLegacy.apk /system/priv-app/DownloadProvider/DownloadProvider.apk
'''.split()
MODULES = '''adbd adservices appsearch art btservices configinfrastructure conscrypt extservices healthfitness i18n ipsec media
media.swcodec mediaprovider neuralnetworks ondevicepersonalization os.statsd permission resolv rkpd runtime scheduling sdkext
tethering tzdata uwb virt vndk.v31 wifi'''
SET = {
    'ro.product.locale': 'en-GB', 'ro.adb.secure': '1', 'ro.trove.tablet': '1', 'persist.sys.usb.config': 'adb',
    'ro.setupwizard.mode': 'DISABLED', 'persist.traced.enable': '0', 'ro.apex.updatable': 'true',
}
image, whole = Path(sys.argv[1]), '--whole' in sys.argv
work = Path(tempfile.mkdtemp(prefix='trove-check-'))
wrong = []


def debugfs(*commands):
    script = work / 'commands'
    script.write_text('\n'.join(commands) + '\n')
    done = subprocess.run(['debugfs', '-f', script, image], capture_output=True, text=True, check=True)
    return done.stdout + done.stderr


def expect(true, what):
    if not true:
        wrong.append(what)


def read(path):
    (work / 'file').unlink(missing_ok=True)
    debugfs(f'dump {path} {work}/file')
    return (work / 'file').read_bytes() if (work / 'file').exists() else None


def file(path, mode, owner=(0, 0), label=FILE, same=None):
    """Who may use it, and that it is the one that was built."""
    about = debugfs(f'stat {path}', f'ea_get {path} security.selinux')
    found = re.search(r'Mode: +(\d+).*?User: +(\d+) +Group: +(\d+)', about, re.S)
    if not found:
        wrong.append(f'missing: {path}')
        return
    expect(int(found[1], 8) & 0o777 == mode, f'{path}: mode {found[1]}')
    expect((int(found[2]), int(found[3])) == owner, f'{path}: owner {found[2]}:{found[3]}')
    expect(label in about, f'{path}: label')
    if same is not None:
        expect(read(path) == same, f'{path}: another file')


def certificate(apk):
    said = subprocess.run(['apksigner', 'verify', '--min-sdk-version', '31', '--print-certs', apk], capture_output=True, text=True).stdout
    return set(re.findall(r'certificate SHA-256 digest: (\w+)', said))


done = subprocess.run(['e2fsck', '-fn', image], capture_output=True, text=True)
expect(done.returncode == 0, 'the file system is not clean')

app, libnet = BUILD / 'trove-tablet.apk', BUILD / 'lib/arm64-v8a/libnet.so'
file('/system/priv-app/Trove/Trove.apk', 0o644, same=app.read_bytes())
file('/system/priv-app/Trove/lib/arm64/libnet.so', 0o755, same=libnet.read_bytes())
for one in (f for f in (HERE.parent / 'system').rglob('*') if f.is_file()):
    file(f'/system/{one.relative_to(HERE.parent / "system")}', 0o644, same=one.read_bytes())
file('/system/product/overlay/TroveSystem/TroveSystem.apk', 0o644, same=(BUILD / 'overlay.apk').read_bytes())
file('/system/product/overlay/TroveKeyboard/TroveKeyboard.apk', 0o644, same=(BUILD / 'keyboard.apk').read_bytes())
file('/system/product/media/bootanimation.zip', 0o644, same=(BUILD / 'bootanimation.zip').read_bytes())
file('/adb_keys', 0o640, (0, 2000), ADB, (Path.home() / '.android/adbkey.pub').read_bytes())
file('/system/bin/rw-system.sh', 0o755, (0, 2000), 'u:object_r:phhsu_exec:s0')
script = read('/system/bin/rw-system.sh') or b''
expect(b'remount,rw /system' not in script and b'mount -o bind' in script, 'rw-system.sh is not as it should be')
expect(subprocess.run(['sh', '-n'], input=script, capture_output=True).returncode == 0, 'rw-system.sh does not parse')

# In the order Android reads them: what is said last counts.
found = {}
for path in ('/system/build.prop', '/system/system_ext/etc/build.prop', '/system/product/etc/build.prop'):
    for line in (read(path) or b'').decode().splitlines():
        name, is_one, value = line.partition('=')
        if is_one and not name.startswith('#'):
            found[name.strip()] = value
for name, value in SET.items():
    expect(found.get(name) == value, f'{name} is {found.get(name)}')
expect('/' in found.get('persist.sys.timezone', ''), 'no time zone')
# Without this the tablet's old product partition would lie over the new one.
expect(b'/product' in (read('/system/system_ext/etc/init/config/skip_mount.cfg') or b''), 'skip_mount.cfg')

for path in NEEDED:
    expect('Inode:' in debugfs(f'stat {path}'), f'missing: {path}')
# Every module there is a folder for in the source is there as a file, too.
modules = set(re.findall(r'/(com\.android\.[\w.]+?)\.c?apex/', debugfs('ls -p /system/apex', 'ls -p /system/system_ext/apex')))
expect({'com.android.' + m for m in MODULES.split()} <= modules,
       f'modules missing: { {"com.android." + m for m in MODULES.split()} - modules}')
expect(modules & {'com.android.vndk.current', 'com.android.vndk.v34'}, 'modules missing: the libraries of this Android')
if not whole:
    left = []
    for line in (HERE / 'remove.txt').read_text().splitlines():
        if line and not line.startswith('#'):
            folder, _, names = line.partition(': ')
            left += [f'/system/{folder}/{n}' for n in names.split() if '*' not in n]
    for path, said in zip(left, debugfs(*(f'stat {p}' for p in left)).split('debugfs: stat ')[1:]):
        expect('Inode:' not in said, f'still there: {path}')

# Signed like the system itself, or it would be an app like any other.
(work / 'system.apk').write_bytes(read('/system/framework/framework-res.apk'))
expect(certificate(work / 'system.apk') & certificate(app), "the app is not signed with the system's key")

print('\n'.join(wrong) if wrong else f'{image.name} is as it should be')
sys.exit(bool(wrong))
