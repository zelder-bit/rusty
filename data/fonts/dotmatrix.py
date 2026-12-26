#!/usr/bin/env python3
"""Make RustyDotMatrix.ttf, the score display font of Pinball mode.

Every pixel of Pixelify Sans becomes a round dot on an even grid. Only needed
to rebuild the font: `pip install fonttools`, then run this from data/fonts.
"""
import math

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.pointInsidePen import PointInsidePen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

FAMILY = "Rusty Dot Matrix"
LEFT, BASE = 60, -12  # where Pixelify's pixel grid starts
CELL_W, CELL_H = 91, 91.9  # the size of one of its pixels
PITCH, RADIUS = 100, 44  # dot spacing and size, in 1/1000 em
ROWS = range(-3, 11)

src = TTFont("PixelifySans.ttf")
cmap, shapes = src.getBestCmap(), src.getGlyphSet()


def dot_glyph():
    pen = TTGlyphPen(None)
    pts = [(RADIUS * math.cos(-a * math.pi / 4), RADIUS * math.sin(-a * math.pi / 4)) for a in range(8)]
    pen.moveTo(tuple(map(round, pts[0])))
    for p in pts[1:]:
        pen.lineTo(tuple(map(round, p)))
    pen.closePath()
    return pen.glyph()


def lit(name, col, row):
    pen = PointInsidePen(shapes, (LEFT + CELL_W * (col + 0.5), BASE + CELL_H * (row + 0.5)))
    shapes[name].draw(pen)
    return pen.getResult()


glyphs, metrics, chars = {".notdef": TTGlyphPen(None).glyph(), "dot": dot_glyph()}, {".notdef": (600, 0), "dot": (100, 0)}, {}
for code, name in cmap.items():
    chars[code] = name
    if name in glyphs:
        continue
    cols = max(1, round(shapes[name].width / CELL_W))
    pen = TTGlyphPen(glyphs)
    for col in range(cols):
        for row in ROWS:
            if lit(name, col, row):
                pen.addComponent("dot", (1, 0, 0, 1, col * PITCH + PITCH // 2, row * PITCH + PITCH // 2))
    glyphs[name] = pen.glyph()
    metrics[name] = (cols * PITCH, 0)

fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(list(glyphs))
fb.setupCharacterMap(chars)
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics({n: (w, fb.font["glyf"][n].xMin if fb.font["glyf"][n].numberOfContours else 0) for n, (w, _) in metrics.items()})
fb.setupHorizontalHeader(ascent=1000, descent=-300)
fb.setupNameTable({
    "copyright": src["name"].getDebugName(0),
    "familyName": FAMILY,
    "styleName": "Regular",
    "fullName": FAMILY,
    "psName": "RustyDotMatrix",
    "licenseDescription": "SIL Open Font License 1.1. Made from Pixelify Sans by dotmatrix.py.",
})
fb.setupOS2(sTypoAscender=1000, sTypoDescender=-300, usWinAscent=1000, usWinDescent=300)
fb.setupPost()
fb.font["head"].created = fb.font["head"].modified = 0
fb.font.recalcTimestamp = False
fb.save("RustyDotMatrix.ttf")
