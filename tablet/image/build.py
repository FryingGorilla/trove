#!/usr/bin/env -S python3 -I
"""Makes the tablet's system image: a generic Android without everything Trove
does not need, and with Trove in it.

    image/build.py generic.img build/system.img [--whole]

`--whole` takes nothing away. It is there to find out whether a tablet that does
not start misses something.

Nothing here needs root: the image is changed with debugfs (e2fsprogs).
"""
import re
import shutil
import subprocess
import sys
import tempfile
from fnmatch import fnmatch
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILD = HERE.parent / 'build'
# Overlays for no device in particular. All others are for other devices.
OVERLAYS = {
    'LatinIME__auto_generated_rro_product.apk', 'LineageSettingsProvider__auto_generated_rro_product.apk',
    'NetworkStackOverlay.apk', 'SettingsProvider__auto_generated_rro_product.apk',
    'Settings__auto_generated_rro_product.apk', 'framework-res__auto_generated_rro_product.apk',
    'org.lineageos.platform-res__auto_generated_rro_product.apk', 'treble-overlay-highpriomisc.apk',
}


class Image:
    """An ext4 image, without mounting it."""

    def __init__(self, path):
        self.path = path
        self.work = Path(tempfile.mkdtemp(prefix='trove-image-'))

    def run(self, commands, write=False):
        if not commands:
            return ''
        script = self.work / 'commands'
        script.write_text('\n'.join(commands) + '\n')
        done = subprocess.run(['debugfs', *(['-w'] if write else []), '-f', script, self.path],
                              capture_output=True, text=True, check=True)
        # It reports failures in words only.
        words = [line for line in done.stderr.splitlines() if line and not line.startswith('debugfs ')]
        if write and words:
            raise SystemExit('debugfs: ' + '\n'.join(words[:10]))
        return done.stdout

    def list(self, folders):
        """{folder: [(name, is a folder)]}; a folder that is not there is left out."""
        found, now = {}, None
        for line in self.run([f'ls -p {folder}' for folder in folders]).splitlines():
            if line.startswith('debugfs: ls -p '):
                now = line.removeprefix('debugfs: ls -p ')
            elif line.startswith('/') and now:
                _, inode, mode, _, _, name, *_ = line.split('/')
                if inode != '0' and name not in ('', '.', '..'):
                    found.setdefault(now, []).append((name, mode.startswith('04')))
        return found

    def remove(self, paths):
        """Files, and folders with all in them. Gives back how many files went."""
        files, folders, level = [], [], []
        for parent, entries in self.list(sorted({p.rpartition('/')[0] for p in paths})).items():
            for name, folder in entries:
                if f'{parent}/{name}' in paths:
                    (level if folder else files).append(f'{parent}/{name}')
        missing = set(paths) - set(files) - set(level)
        if missing:
            raise SystemExit(f'not in the image: {sorted(missing)}')
        while level:
            folders += level
            below = []
            for folder, entries in self.list(level).items():
                for name, deeper in entries:
                    (below if deeper else files).append(f'{folder}/{name}')
            level = below
        self.run([f'rm {f}' for f in files] + [f'rmdir {f}' for f in reversed(folders)], write=True)
        return len(files)

    def read(self, path):
        copy = self.work / 'read'
        copy.unlink(missing_ok=True)
        self.run([f'dump {path} {copy}'])
        return copy.read_bytes()

    def write(self, path, content, mode=0o644, label=b'u:object_r:system_file:s0\0', owner=(0, 0)):
        """A new file, or another one in its place."""
        parent, _, name = path.rpartition('/')
        folders, missing = [f for f in parent.split('/') if f], []
        for i in range(1, len(folders) + 1):
            above, folder = '/' + '/'.join(folders[:i - 1]), '/' + '/'.join(folders[:i])
            if missing or not self.there(above, folders[i - 1]):
                missing.append(folder)
        source, tag = self.work / 'write', self.work / 'label'
        source.write_bytes(content)
        tag.write_bytes(label)
        commands = []
        for folder in missing:
            commands += [f'mkdir {folder}', f'sif {folder} mode 040755', f'ea_set -f {tag} {folder} security.selinux']
        if not missing and self.there(parent or '/', name):
            commands.append(f'rm {path}')
        commands += [f'write {source} {path}', f'sif {path} mode 0100{mode:o}', f'sif {path} uid {owner[0]}',
                     f'sif {path} gid {owner[1]}', f'ea_set -f {tag} {path} security.selinux']
        self.run(commands, write=True)

    def there(self, folder, name):
        return name in [n for n, _ in self.list([folder]).get(folder, [])]

    def change(self, path, edit):
        """Changes a text file; who may do what with it stays as it is."""
        before = self.read(path).decode()
        after = edit(before)
        if before == after:
            raise SystemExit(f'nothing changed in {path}')
        kept, tag = self.run([f'stat {path}']), self.work / 'kept'
        self.run([f'ea_get -f {tag} {path} security.selinux'])
        mode, user, group = (re.search(rf'{what}: +(\d+)', kept)[1] for what in ('Mode', 'User', 'Group'))
        self.write(path, after.encode(), int(mode, 8), tag.read_bytes(), (int(user), int(group)))


def check(path, *options):
    """e2fsck gives 1 when it put something right."""
    done = subprocess.run(['e2fsck', '-f', *options, path], capture_output=True, text=True)
    if done.returncode > 1:
        raise SystemExit(f'e2fsck: {done.stdout[-800:]}{done.stderr[-400:]}')
    return done.returncode


def properties(new):
    def edit(text):
        for name, value in new.items():
            text = re.sub(rf'(?m)^{re.escape(name)}=.*\n?', '', text)
        return text.rstrip('\n') + '\n\n# Trove\n' + ''.join(f'{n}={v}\n' for n, v in new.items())
    return edit


def still(text):
    """Without the part that tries to make the system writable at every start."""
    start = text.index('if ! getprop ro.vendor.build.fingerprint |grep samsung/;then\n    if mount -o remount,rw /system')
    end = text.index('\nfi\n', start) + len('\nfi\n')
    return text[:start] + text[end:]


def main():
    whole = '--whole' in sys.argv
    source, target = [a for a in sys.argv[1:] if not a.startswith('--')]
    key = (Path.home() / '.android/adbkey.pub').read_bytes()
    zone = str(Path('/etc/localtime').resolve()).partition('/zoneinfo/')[2]

    print('copying')
    subprocess.run(['cp', '--reflink=auto', source, target], check=True)
    Path(target).chmod(0o644)
    # Blocks are shared between equal files in there; room to take them apart first.
    with open(target, 'r+b') as grown:
        grown.truncate(Path(source).stat().st_size + (1 << 30))
    check(target, '-y')
    subprocess.run(['resize2fs', target], check=True, capture_output=True)
    check(target, '-y', '-E', 'unshare_blocks')
    image = Image(target)

    gone = 0
    if not whole:
        paths = set()
        for line in (HERE / 'remove.txt').read_text().splitlines():
            if line and not line.startswith('#'):
                folder, _, names = line.partition(': ')
                folder = f'/system/{folder}'
                for name in names.split():
                    paths |= {f'{folder}/{name}'} if '*' not in name else {
                        f'{folder}/{n}' for n, d in image.list([folder])[folder]
                        if fnmatch(n, name.rstrip('/')) and (d or not name.endswith('/'))}
        overlays = image.list(['/system/product/overlay'])['/system/product/overlay']
        if not OVERLAYS <= {name for name, _ in overlays}:
            raise SystemExit('the overlays to keep are not all there')
        paths |= {f'/system/product/overlay/{name}' for name, _ in overlays if name not in OVERLAYS}
        gone = image.remove(paths)
    print(f'{gone} files taken out')

    app, files = '/system/priv-app/Trove', HERE.parent / 'system'
    image.write(f'{app}/Trove.apk', (BUILD / 'trove-tablet.apk').read_bytes())
    image.write(f'{app}/lib/arm64/libnet.so', (BUILD / 'lib/arm64-v8a/libnet.so').read_bytes(), 0o755)
    for file in sorted(f for f in files.rglob('*') if f.is_file()):
        image.write(f'/system/{file.relative_to(files)}', file.read_bytes())
    image.write('/system/product/overlay/TroveSystem/TroveSystem.apk', (BUILD / 'overlay.apk').read_bytes())
    image.write('/system/product/overlay/TroveKeyboard/TroveKeyboard.apk', (BUILD / 'keyboard.apk').read_bytes())
    for name in ('bootanimation.zip', 'bootanimation-dark.zip'):
        image.write(f'/system/product/media/{name}', (BUILD / 'bootanimation.zip').read_bytes())

    # As it comes, the image lets anybody with a cable in. Only this computer may.
    image.write('/adb_keys', key, 0o640, b'u:object_r:adb_keys_file:s0\0', owner=(0, 2000))
    image.change('/system/build.prop', properties({
        # English with the day before the month, and 24 hours.
        'ro.product.locale': 'en-GB', 'ro.adb.secure': '1', 'persist.sys.timezone': zone,
        # Its modules are read from their files, as in the tablet's own system.
        # Without this Android wants them unpacked, which remove.txt takes out.
        'ro.apex.updatable': 'true',
    }))
    image.change('/system/product/etc/build.prop', properties({
        'ro.trove.tablet': '1', 'ro.adb.secure': '1', 'persist.sys.usb.config': 'adb',
        'ro.setupwizard.mode': 'DISABLED', 'persist.traced.enable': '0',
    }))
    image.change('/system/bin/rw-system.sh', still)

    print('making it small')
    check(target, '-y')
    subprocess.run(['resize2fs', '-M', target], check=True, capture_output=True)
    if check(target, '-n'):
        raise SystemExit('the image is not clean')
    print(f'{target}: {Path(target).stat().st_size >> 20} MB, before {Path(source).stat().st_size >> 20} MB')
    shutil.rmtree(image.work)


main()
