#!/usr/bin/env python3
"""Draws book.png: the notebook lying open, for the lock screen (hyprlock.conf
puts the clock, the name's line and the rules over it). Left, the black page
with the lettering of the rules; right, a ruled page for the name. Sizes here
and positions in hyprlock.conf go together: the book is 1100 x 640, each page
540 wide, with 30 px left around it for its shadow."""
import random
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

HERE = Path(__file__).parent
W, H, PAGE, SPINE, PAD = 1100, 640, 540, 20, 30
INK, PAPER, BLACK, CHALK = (27, 27, 31), (231, 225, 207), (11, 11, 12), (226, 221, 208)
RULE_FROM, RULE_STEP = 150, 38


def grain(size, strength, seed):
    """Paper is never one flat colour."""
    random.seed(seed)
    noise = Image.effect_noise(size, strength).convert("L")
    return noise.filter(ImageFilter.GaussianBlur(0.6))


def page(color, seed, strength):
    base = Image.new("RGB", (PAGE, H), color)
    shade = grain((PAGE, H), strength, seed)
    return ImageChops.multiply(base, Image.merge("RGB", [shade.point(lambda v: 205 + v * 50 // 255)] * 3))


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "book.png"
    gothic = lambda size: ImageFont.truetype(str(HERE / "UnifrakturCook-Bold.ttf"), size)
    book = Image.new("RGB", (W, H), BLACK)

    # The black page: a thin frame and the lettering in the white of chalk.
    left = page((22, 22, 24), 1, 26)
    d = ImageDraw.Draw(left)
    d.rectangle([16, 16, PAGE - 17, H - 17], outline=(58, 56, 54), width=1)
    d.rectangle([22, 22, PAGE - 23, H - 23], outline=(38, 37, 36), width=1)
    d.text((PAGE / 2, 78), "Death Note", font=gothic(70), fill=CHALK, anchor="mm")
    d.line([PAGE / 2 - 150, 128, PAGE / 2 + 150, 128], fill=(120, 20, 26), width=2)
    d.text((PAGE / 2, 166), "How to use it", font=gothic(34), fill=(190, 186, 176), anchor="mm")
    book.paste(left, (0, 0))

    # The page for names: ruled, a red margin, darker towards the spine.
    right = page(PAPER, 2, 14)
    d = ImageDraw.Draw(right)
    for y in range(RULE_FROM, H - 30, RULE_STEP):
        d.line([28, y, PAGE - 24, y], fill=(158, 170, 184), width=1)
    d.line([64, 24, 64, H - 24], fill=(196, 96, 96), width=1)
    d.text((PAGE - 34, H - 30), "I", font=gothic(20), fill=(120, 116, 108), anchor="mm")
    book.paste(right, (PAGE + SPINE, 0))

    # The spine, and the pages curving down into it.
    fold = Image.new("L", (W, H), 0)
    f = ImageDraw.Draw(fold)
    for x in range(120):
        dark = int(150 * (1 - x / 120) ** 2.2)
        f.line([PAGE + SPINE + x, 0, PAGE + SPINE + x, H], fill=dark)
        f.line([PAGE - 1 - x, 0, PAGE - 1 - x, H], fill=dark)
    f.rectangle([PAGE, 0, PAGE + SPINE - 1, H], fill=235)
    book = Image.composite(Image.new("RGB", (W, H), (0, 0, 0)), book, fold)
    # The edges of the pages under the top ones.
    d = ImageDraw.Draw(book)
    for i, tone in enumerate((70, 52, 38)):
        d.line([W - 1 - i, 6, W - 1 - i, H - 6], fill=(tone + 110, tone + 104, tone + 90))
        d.line([i, 6, i, H - 6], fill=(tone, tone, tone))

    # On the desk: a soft shadow all round, heavier below.
    full = Image.new("RGBA", (W + 2 * PAD, H + 2 * PAD), (0, 0, 0, 0))
    shadow = Image.new("L", full.size, 0)
    ImageDraw.Draw(shadow).rounded_rectangle([PAD - 2, PAD + 8, PAD + W + 2, PAD + H + 14], radius=6, fill=210)
    full.putalpha(shadow.filter(ImageFilter.GaussianBlur(12)))
    mask = Image.new("L", (W, H), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, W - 1, H - 1], radius=5, fill=255)
    full.paste(book, (PAD, PAD), mask)
    full.save(out, optimize=True)
    print(out, full.size)


main()
