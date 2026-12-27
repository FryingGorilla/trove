#!/usr/bin/env python3
"""Rewrite the phone over USB from its initramfs debug shell (telnet, root).

Useful when the image does not boot far enough to offer SSH: no buttons and no
recovery needed. Writes the images from build.sh and verifies every byte.
"""

import hashlib
import os
import re
import socket
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import split  # noqa: E402

PHONE = "172.16.42.1"
WORK = os.path.expanduser("~/.local/share/trove-s7")


def shell(cmd, seconds=180):
    """Run one command in the telnet shell and return its output."""
    with socket.create_connection((PHONE, 23), timeout=10) as s:
        s.settimeout(1)

        def read(until, limit):
            out, end = b"", time.time() + limit
            while time.time() < end:
                try:
                    chunk = s.recv(65536)
                except TimeoutError:
                    continue
                if not chunk:
                    break
                for verb, opt in re.findall(rb"\xff([\xfb-\xfe])(.)", chunk, re.S):
                    reply = b"\xfe" if verb in (b"\xfb", b"\xfc") else b"\xfc"
                    s.sendall(b"\xff" + reply + opt)
                out += re.sub(rb"\xff[\xfb-\xfe].", b"", chunk, flags=re.S)
                if until and re.search(until, out):
                    break
            return out

        read(None, 2)
        # The quotes keep the echoed command line from matching the markers
        sep = " " if cmd.endswith("&") else "; "  # "&;" is a syntax error
        s.sendall(f"echo BE''GIN; {cmd}{sep}echo E''ND\n".encode())
        out = read(rb"\nEND\r?\n", seconds).decode(errors="replace")
    match = re.search(r"\nBEGIN\r?\n(.*?)\r?\n?END\r?\n", out, re.S)
    if not match:
        raise SystemExit(f"No answer from the phone to: {cmd}\n{out[-500:]}")
    return match.group(1).replace("\r", "").strip()


def write(path, partlabel):
    device = shell(f"blkid | grep 'PARTLABEL=\"{partlabel}\"' | cut -d: -f1")
    if not re.fullmatch(r"/dev/sd[a-z]\d+", device):
        raise SystemExit(f"Partition {partlabel} not found: {device!r}")
    size = os.path.getsize(path)
    blocks = int(shell(f"cat /sys/class/block/{device[5:]}/size"))
    if size > blocks * 512:
        raise SystemExit(f"{path} does not fit {partlabel}")
    if shell(f"grep -c '^{device} ' /proc/mounts") != "0":
        raise SystemExit(f"{device} is mounted")

    print(f"Writing {path} ({size} bytes) to {partlabel} {device}")
    shell(
        f"rm -f /tmp/written; (nc -l -p 9000 </dev/null | dd of={device} "
        "bs=1048576 iflag=fullblock 2>/dev/null; sync; touch /tmp/written) "
        ">/dev/null 2>&1 &"
    )
    time.sleep(2)
    want = hashlib.sha256()
    with open(path, "rb") as f, socket.create_connection((PHONE, 9000), 30) as s:
        while chunk := f.read(1 << 20):
            want.update(chunk)
            s.sendall(chunk)
        s.shutdown(socket.SHUT_WR)
    shell("while [ ! -f /tmp/written ]; do sleep 1; done")
    got = shell(
        f"echo 3 > /proc/sys/vm/drop_caches; head -c {size} {device} | sha256sum"
    ).split()[0]
    if got != want.hexdigest():
        raise SystemExit(f"Verification failed for {partlabel}")
    print(f"Verified {partlabel}")


if __name__ == "__main__":
    split.split()
    write(split.BOOTFS, "SYSTEM")
    write(split.ROOTFS, "USERDATA")
    write(f"{WORK}/out/boot.img", "BOOT")
    os.remove(split.BOOTFS)
    os.remove(split.ROOTFS)
    shell("(sleep 2; reboot -f) >/dev/null 2>&1 &", 20)
    print("Done. The phone is rebooting.")
