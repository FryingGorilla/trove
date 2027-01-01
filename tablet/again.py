#!/usr/bin/env -S python3 -I
"""Makes a tablet in fastbootd start fastbootd anew, in the slot that is active.
The fastboot program does not pass that on: to it, the tablet is there already.

    again.py [SERIAL]
"""
import fcntl
import os
import struct
import sys
from ctypes import addressof, create_string_buffer
from pathlib import Path

CLAIM, RELEASE, BULK = 0x8004550F, 0x80045510, 0xC0185502  # linux/usbdevice_fs.h


def read(path):
    return path.read_text().strip() if path.exists() else ''


def find(serial):
    for interface in Path('/sys/bus/usb/devices').glob('*:*'):
        if [read(interface / f'bInterface{n}') for n in ('Class', 'SubClass', 'Protocol')] != ['ff', '42', '03']:
            continue
        device = interface.resolve().parent
        if not serial or read(device / 'serial') == serial:
            yield device, interface


found = list(find(sys.argv[1] if len(sys.argv) > 1 else ''))
if len(found) != 1:
    sys.exit(f'{len(found)} tablets to choose from')
device, interface = found[0]
ends = {read(e / 'direction'): int(read(e / 'bEndpointAddress'), 16) for e in interface.glob('ep_*') if read(e / 'type') == 'Bulk'}
number = struct.pack('I', int(read(interface / 'bInterfaceNumber'), 16))
usb = os.open(f'/dev/bus/usb/{int(read(device / "busnum")):03}/{int(read(device / "devnum")):03}', os.O_RDWR)


def transfer(end, buffer, length):
    return fcntl.ioctl(usb, BULK, struct.pack('IIIxxxxQ', ends[end], length, 5000, addressof(buffer)))


fcntl.ioctl(usb, CLAIM, number)
command = b'reboot-fastboot'
transfer('out', create_string_buffer(command), len(command))
answer = create_string_buffer(256)
transfer('in', answer, 256)
print(answer.value.decode(errors='replace'))
sys.exit(not answer.value.startswith(b'OKAY'))
