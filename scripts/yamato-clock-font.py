#!/usr/bin/env python3
"""Build the hyprlock clock from the ten outlines used on the desktop."""

import re
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path

root = Path(__file__).resolve().parents[1]
source = (root / "src/features/miku/face.rs").read_text()
paths = re.findall(r'"(M[^"]+)"', source.split("const DIGITS:", 1)[1].split("];", 1)[0])
if len(paths) != 10:
    raise ValueError("Expected ten clock outlines")

order = [".notdef", "space", "colon", *"0123456789"]
colon = "M14 24 L28 27 L25 42 L11 39 Z M14 62 L28 65 L25 80 L11 77 Z"
outlines = ["", "", colon, *paths]
font = FontBuilder(1100, isTTF=True)
font.setupGlyphOrder(order)
font.setupCharacterMap({32: "space", 58: "colon", **{ord(c): c for c in "0123456789"}})
shapes = {}
metrics = {}
for name, data in zip(order, outlines, strict=True):
    pen = TTGlyphPen(None)
    parse_path(data, TransformPen(pen, (10, 0, 0, -10, 32, 1040)))
    shape = pen.glyph()
    shapes[name] = shape
    left = min((p[0] for p in getattr(shape, "coordinates", ())), default=0)
    metrics[name] = (454 if name in {"colon", "space"} else 830, left)
font.setupGlyf(shapes)
font.setupHorizontalMetrics(metrics)
font.setupHorizontalHeader(ascent=1070, descent=-30)
font.setupNameTable({
    "familyName": "Yamato Dial",
    "styleName": "Regular",
    "uniqueFontIdentifier": "Yamato Dial Regular 1.0",
    "fullName": "Yamato Dial",
    "psName": "YamatoDial-Regular",
    "version": "Version 1.0",
})
font.setupOS2(sTypoAscender=1070, sTypoDescender=-30, usWinAscent=1070,
              usWinDescent=30, sCapHeight=1040, sxHeight=1040)
font.setupPost()
font.font.recalcTimestamp = False
font.font["head"].created = font.font["head"].modified = 3869596800
font.save(root / "styles/YamatoDial.ttf")
