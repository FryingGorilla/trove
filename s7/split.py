#!/usr/bin/env python3
"""Split build.sh's disk image into its boot and root filesystems.

The S7's 3.18 kernel cannot open a disk image with 4096-byte sectors inside a
partition (losetup --sector-size needs Linux 4.14), so the two filesystems go on
separate Android partitions: boot on SYSTEM, root on USERDATA. postmarketOS
finds them by their labels.
"""

import os
import struct
import subprocess

WORK = os.path.expanduser("~/.local/share/trove-s7")
SECTOR = 4096
BOOTFS = f"{WORK}/bootfs.img"
ROOTFS = f"{WORK}/rootfs.img"


def split():
    simg2img = subprocess.check_output(
        ["nix", "build", "--no-link", "--print-out-paths", "nixpkgs#simg2img"],
        text=True,
    ).split()[-1]
    raw = f"{WORK}/disk.raw"
    subprocess.run(
        [f"{simg2img}/bin/simg2img", f"{WORK}/out/samsung-hero2lte.img", raw],
        check=True,
    )
    with open(raw, "rb") as f:
        f.seek(SECTOR)
        header = f.read(92)
        if header[:8] != b"EFI PART":
            raise SystemExit("No 4096-byte-sector partition table in the image")
        table = struct.unpack("<Q", header[72:80])[0]
        count, entry_size = struct.unpack("<II", header[80:88])
        f.seek(table * SECTOR)
        entries = f.read(count * entry_size)
        for index, path in enumerate((BOOTFS, ROOTFS)):
            entry = entries[index * entry_size :]
            first, last = struct.unpack("<QQ", entry[32:48])
            left = (last - first + 1) * SECTOR
            f.seek(first * SECTOR)
            with open(path, "wb") as out:
                while left:
                    chunk = f.read(min(left, 1 << 22))
                    out.write(chunk)
                    left -= len(chunk)
    os.remove(raw)


if __name__ == "__main__":
    split()
