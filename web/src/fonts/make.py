"""Makes the terminal's font from JetBrains Mono. How to run it: README.md.

xterm draws a terminal from page elements, one line box per row, so arrows, boxes
and blocks join up only if their shapes reach the edges of that box. The ones here
go slightly past it, and the page cuts off the rest.
"""

import sys
from pathlib import Path

from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

WIDTH, TOP, BOTTOM = 600, 1020, -300
MIDDLE = (TOP + BOTTOM) / 2
# A row is a whole number of pixels, up to 5% taller than the font asks for.
PAST = 34
# Sideways, into the part of the prompt whose colour the shape continues.
BACK = 40
STROKE = 80

KEEP = [
    (0x20, 0x24F),  # Latin
    (0x2B0, 0x2FF),
    (0x370, 0x4FF),  # Greek, Cyrillic
    (0x2000, 0x20BF),  # punctuation, currency
    (0x2100, 0x214F),
    (0x2190, 0x23FF),  # arrows, mathematics, technical
    (0x2460, 0x27BF),  # boxes, blocks, shapes, ticks
    (0xE0A0, 0xE0B3),  # prompt symbols
    (0xFFFD, 0xFFFD),
]


def add(font, code, glyph, name=None):
    name = name or f"uni{code:04X}"
    glyph.recalcBounds(font["glyf"])
    font["glyf"][name] = glyph
    font["hmtx"][name] = (WIDTH, glyph.xMin)
    if name not in font.getGlyphOrder():
        font.setGlyphOrder([*font.getGlyphOrder(), name])
    if code is not None:
        for table in font["cmap"].tables:
            if table.isUnicode():
                table.cmap[code] = name


def polygon(points):
    pen = TTGlyphPen(None)
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


def stretch(font):
    """Blocks and prompt arrows end exactly at the row's edge: go past it."""
    cmap, glyf = font.getBestCmap(), font["glyf"]
    for code in [*range(0x2580, 0x25A0), *range(0xE0B0, 0xE0B4)]:
        glyph = glyf[cmap[code]]
        for i, (x, y) in enumerate(glyph.coordinates):
            if y >= TOP:
                glyph.coordinates[i] = (x, y + PAST)
            elif y <= BOTTOM:
                glyph.coordinates[i] = (x, y - PAST)
        glyph.recalcBounds(glyf)


def curve(pen, wide, tall, back=False):
    """The right half of an ellipse around the middle of the left edge."""
    top, bottom = MIDDLE + tall, MIDDLE - tall
    # Quadratic curves, two to a quarter: close enough to a true ellipse.
    bend, half = 0.4142, 0.7071
    points = [
        [(wide * bend, top), (wide * half, MIDDLE + tall * half)],
        [(wide, MIDDLE + tall * bend), (wide, MIDDLE)],
        [(wide, MIDDLE - tall * bend), (wide * half, MIDDLE - tall * half)],
        [(wide * bend, bottom), (0, bottom)],
    ]
    if not back:
        for control, end in points:
            pen.qCurveTo(control, end)
        return
    ends = [(0, top), *(end for _, end in points)]
    for (control, _), end in zip(reversed(points), reversed(ends[:-1])):
        pen.qCurveTo(control, end)


def round_end(outline):
    tall = TOP - MIDDLE + PAST
    pen = TTGlyphPen(None)
    if outline:
        pen.moveTo((0, MIDDLE + tall))
        curve(pen, WIDTH, tall)
        pen.lineTo((0, MIDDLE - tall + STROKE))
        curve(pen, WIDTH - STROKE, tall - STROKE, back=True)
    else:
        pen.moveTo((-BACK, MIDDLE + tall))
        pen.lineTo((0, MIDDLE + tall))
        curve(pen, WIDTH, tall)
        pen.lineTo((-BACK, MIDDLE - tall))
    pen.closePath()
    return pen.glyph()


def mirror(font, glyph):
    glyph.coordinates.translate((-WIDTH, 0))
    glyph.coordinates.scale((-1, 1))
    glyph.recalcBounds(font["glyf"])
    return glyph


def prompt_ends(font):
    """Round and slanted ends, which JetBrains Mono does not have."""
    top, bottom, half = TOP + PAST, BOTTOM - PAST, STROKE / 2
    add(font, 0xE0B4, round_end(False))
    add(font, 0xE0B5, round_end(True))
    add(font, 0xE0B6, mirror(font, round_end(False)))
    add(font, 0xE0B7, mirror(font, round_end(True)))
    left, right = -BACK, WIDTH + BACK
    down = [(-half, top), (half, top), (WIDTH + half, bottom), (WIDTH - half, bottom)]
    up = [(WIDTH - half, top), (WIDTH + half, top), (half, bottom), (-half, bottom)]
    add(font, 0xE0B8, polygon([(left, top), (0, top), (WIDTH, bottom), (left, bottom)]))
    add(font, 0xE0B9, polygon(down))
    add(font, 0xE0BA, polygon([(WIDTH, top), (right, top), (right, bottom), (0, bottom)]))
    add(font, 0xE0BB, polygon(up))
    add(font, 0xE0BC, polygon([(left, top), (WIDTH, top), (0, bottom), (left, bottom)]))
    add(font, 0xE0BD, polygon(up))
    add(font, 0xE0BE, polygon([(0, top), (right, top), (right, bottom), (WIDTH, bottom)]))
    add(font, 0xE0BF, polygon(down))


def dots(font):
    """Braille, which spinners and graphs are made of: evenly spaced across cells."""
    size, bend = 88, 88 * 0.4142
    pen = TTGlyphPen(None)
    half = size * 0.7071
    pen.moveTo((0, size))
    for control, end in [
        ((bend, size), (half, half)), ((size, bend), (size, 0)),
        ((size, -bend), (half, -half)), ((bend, -size), (0, -size)),
        ((-bend, -size), (-half, -half)), ((-size, -bend), (-size, 0)),
        ((-size, bend), (-half, half)), ((-bend, size), (0, size)),
    ]:
        pen.qCurveTo(control, end)
    pen.closePath()
    add(font, None, pen.glyph(), "dot")
    step = (TOP - BOTTOM) / 4
    # Which column and row each bit of the character stands for.
    places = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)]
    for code in range(0x2800, 0x2900):
        pen = TTGlyphPen(font["glyf"])
        for bit, (column, row) in enumerate(places):
            if code >> bit & 1:
                x = WIDTH / 4 + column * WIDTH / 2
                pen.addComponent("dot", (1, 0, 0, 1, round(x), round(TOP - step * (row + 0.5))))
        add(font, code, pen.glyph())


def rename(font, style):
    names = font["name"]
    credit = names.getDebugName(0)
    names.names = []
    for number, text in {
        0: credit,
        1: "Trove Mono",
        2: style,
        4: f"Trove Mono {style}",
        6: f"TroveMono-{style}",
        13: "This Font Software is licensed under the SIL Open Font License, Version 1.1.",
        14: "https://openfontlicense.org",
    }.items():
        names.setName(text, number, 3, 1, 0x409)


def make(source, style, target):
    font = TTFont(source, recalcTimestamp=False)
    options = Options(hinting=False, notdef_outline=True, layout_features=[])
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=[c for a, b in KEEP for c in range(a, b + 1)])
    subsetter.subset(font)
    stretch(font)
    prompt_ends(font)
    dots(font)
    rename(font, style)
    font.flavor = "woff2"
    font.save(target)
    print(target, target.stat().st_size)


if __name__ == "__main__":
    source, target = Path(sys.argv[1]), Path(__file__).parent
    for style in ("Regular", "Bold"):
        make(source / f"JetBrainsMonoNL-{style}.ttf", style, target / f"mono-{style.lower()}.woff2")
