#!/usr/bin/env python3
"""Makes res/drawable/ic_*.xml from the Lucide icons Trove's interface uses.

Run after `npm ci` in web/, only when another icon is needed.
"""
import json
import pathlib
import re

NAMES = ['arrow-left', 'check', 'chevron-right', 'grip', 'info', 'lock', 'moon', 'power', 'refresh-cw', 'rotate-cw',
         'sun', 'tablet', 'volume-2', 'wifi', 'wifi-off', 'x', 'zap']
here = pathlib.Path(__file__).parent
icons = here / '../../web/node_modules/@lucide/svelte/dist/icons'


def number(value):
    return format(round(float(value), 3), 'g')


def outline(tag, a):
    """The path of a shape: Android's vectors know nothing but paths."""
    if tag == 'path':
        return a['d']
    if tag == 'line':
        return f"M{a['x1']},{a['y1']}L{a['x2']},{a['y2']}"
    if tag == 'circle':
        x, y, r = float(a['cx']), float(a['cy']), float(a['r'])
        return f'M{number(x - r)},{number(y)}a{number(r)},{number(r)} 0 1 0 {number(2 * r)},0a{number(r)},{number(r)} 0 1 0 {number(-2 * r)},0'
    if tag == 'rect':
        x, y, w, h, r = (float(a.get(k, 0)) for k in ('x', 'y', 'width', 'height', 'rx'))
        corner = f'a{number(r)},{number(r)} 0 0 1 '
        return (f'M{number(x + r)},{number(y)}h{number(w - 2 * r)}{corner}{number(r)},{number(r)}v{number(h - 2 * r)}'
                f'{corner}{number(-r)},{number(r)}h{number(2 * r - w)}{corner}{number(-r)},{number(-r)}v{number(2 * r - h)}'
                f'{corner}{number(r)},{number(-r)}z')
    raise ValueError(tag)


for name in NAMES:
    source = (icons / f'{name}.svelte').read_text()
    node = json.loads(re.search(r'__iconData = (\{.*?\});\n', source, re.S).group(1))['node']
    paths = '\n'.join(
        '    <path android:pathData="%s"\n        android:strokeColor="#FFFFFFFF" android:strokeWidth="2"'
        ' android:strokeLineCap="round" android:strokeLineJoin="round" />' % outline(tag, a) for tag, a, *_ in node)
    (here / f'res/drawable/ic_{name.replace("-", "_")}.xml').write_text(
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="24dp" android:height="24dp" android:viewportWidth="24" android:viewportHeight="24">\n'
        f'{paths}\n</vector>\n')
