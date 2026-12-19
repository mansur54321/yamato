#!/usr/bin/env python3
"""Kami's live wallpaper: ASCII landscapes typed in pale graphite, as two
parallax layers that yamato's paper wall slides as the workspace changes.

Each scene is a density field on a character grid; ridge lines become / \\ _
outlines, fills become a character ramp. Every scene is drawn twice: its sky
(sun, moon, stars) on the paper of the far layer, its land on a transparent near
layer. The far layer is one screen plus 9 x FAR_STEP wide, the near one plus 9 x
NEAR_STEP, so ten workspaces pan across them. Usage:
  gen_wall.py FONT OUTDIR      -> OUTDIR/<scene>.far.png, <scene>.near.png, titles
  gen_wall.py FONT OUTDIR/2560x1080 2560x1080   -> the same for one screen size;
      yamato shows a sheets/<W>x<H>/ that matches the monitor 1:1
"""
import math
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

SCREEN_W, H = map(int, sys.argv[3].split("x")) if sys.argv[3:] else (1920, 1200)
CW, CH = 12, 24                       # character cell
SC, ROWS = SCREEN_W // CW, H // CH    # one screen: 160 x 50 at 1920 x 1200
FAR_STEP, NEAR_STEP = 40, 120         # px per workspace; yamato uses the same
FAR_W, NEAR_W = SCREEN_W + 9 * FAR_STEP, SCREEN_W + 9 * NEAR_STEP
FONT = sys.argv[1]
OUT = Path(sys.argv[2])
RAMP = " .:-=+*%#"

v = (np.arange(ROWS) + 0.5) / ROWS


def grid(width):
    """Draw the next layer `width` px wide: u runs 0..1 across it."""
    global W, COLS, u
    W, COLS = width, width // CW
    u = (np.arange(COLS) + 0.5) / COLS


grid(SCREEN_W)


def fbm(x, seed, octaves=5):
    rng = np.random.default_rng(seed)
    out = np.zeros_like(x)
    amp, freq = 1.0, 1.0
    for _ in range(octaves):
        ph = rng.uniform(0, 2 * math.pi, 3)
        out += amp * (np.sin(x * freq * 6.1 + ph[0]) * 0.5
                      + np.sin(x * freq * 13.7 + ph[1]) * 0.3
                      + np.sin(x * freq * 3.3 + ph[2]) * 0.2)
        amp *= 0.5
        freq *= 2.03
    return out


class Sheet:
    def __init__(self, seed):
        self.ch = np.full((ROWS, COLS), " ", dtype="<U1")
        self.ink = np.zeros((ROWS, COLS))
        self.rng = np.random.default_rng(seed)
        self.want = None    # the layer being drawn: "sky" or "land"
        self.part = None    # what the scene is drawing now

    def drawing(self):
        return self.want is None or self.part == self.want

    def put(self, r, c, ch, ink):
        if self.drawing() and 0 <= r < ROWS and 0 <= c < COLS:
            self.ch[r, c] = ch
            self.ink[r, c] = ink

    def fill(self, mask, density, ink):
        """Fill cells with ramp characters for a density in 0..1."""
        if not self.drawing():
            return
        d = np.clip(density, 0, 0.999)
        mask = mask & (self.rng.random(mask.shape) < 0.25 + d)   # hand-typed, not ruled
        idx = (d * len(RAMP)).astype(int)
        chars = np.array(list(RAMP))[idx]
        self.ch[mask] = chars[mask]
        self.ink[mask] = ink if np.isscalar(ink) else ink[mask]

    def ridge(self, top, ink, fill_density=None, fill_ink=None):
        """Outline a skyline top[c] (row as float) with / \\ _ and fill below."""
        rows = np.round(top).astype(int)
        if fill_density is not None:
            below = np.arange(ROWS)[:, None] > rows[None, :]
            self.fill(below, fill_density, fill_ink if fill_ink is not None else ink * 0.8)
        for c in range(COLS):
            l = rows[c - 1] if c > 0 else rows[c]
            r = rows[c + 1] if c < COLS - 1 else rows[c]
            if r < l:
                ch = "/"
            elif r > l:
                ch = "\\"
            else:
                ch = "_"
            if l < rows[c] > r:
                ch = "_"
            self.put(rows[c], c, ch, ink)
            # steep slopes: close the vertical gap so the line stays continuous
            for rr in range(min(l, rows[c]) + 1, max(l, rows[c])):
                self.put(rr, c, "/" if l > rows[c] else "\\", ink)

    def circle(self, cx, cy, rad, ink, solid=None):
        """A sun or moon: a one-cell outline in cell space (cells are 1:2)."""
        if solid is not None:
            for r in range(int(cy - rad), int(cy + rad) + 1):
                for c in range(int(cx - rad * 2), int(cx + rad * 2) + 1):
                    dx, dy = (c - cx) / (rad * 2), (r - cy) / rad
                    if dx * dx + dy * dy < 0.8:
                        dens = solid(dx, dy)
                        if dens > 0:
                            self.put(r, c, RAMP[min(int(dens * len(RAMP)), len(RAMP) - 1)], ink * 0.8)
        seen = set()
        for k in range(720):
            a = k / 720 * 2 * math.pi
            c, r = round(cx + rad * 2 * math.cos(a)), round(cy + rad * math.sin(a))
            if (r, c) in seen:
                continue
            seen.add((r, c))
            t = math.degrees(math.atan2(math.cos(a), -2 * math.sin(a))) % 180
            ch = "-" if t < 22 or t > 158 else "|" if 68 < t < 112 else ("\\" if t < 90 else "/")
            self.put(r, c, ch, ink)

    def stars(self, n, top=0.0, bottom=0.55, ink=0.45):
        for _ in range(n):
            c = self.rng.integers(0, COLS)
            r = self.rng.integers(int(top * ROWS), int(bottom * ROWS))
            self.put(r, c, self.rng.choice([".", ".", ".", "*", "+", "'"]), ink * self.rng.uniform(0.6, 1))


def mountains(s, night=False):
    s.part = "sky"
    if night:
        s.stars(260, 0, 0.6)
        # milky way: a diagonal drift of dots
        for _ in range(500):
            t = s.rng.uniform(0, 1)
            c = int(t * COLS)
            r = int(0.05 * ROWS + t * 0.35 * ROWS + s.rng.normal(0, 2.2))
            if s.ch[r % ROWS, c] == " ":
                s.put(r, c, s.rng.choice([".", ".", ":", "'"]), 0.32)
        s.circle(SC * 0.84, ROWS * 0.16, 5, 0.55,
                 solid=lambda dx, dy: 0.5 if (dx + 0.45) ** 2 + dy ** 2 > 0.75 else 0)
    else:
        s.circle(SC * 0.82, ROWS * 0.2, 7, 0.5)
    s.part = "land"
    layers = [(0.6, 0.30, 21, 7), (0.7, 0.42, 22, 6), (0.82, 0.58, 23, 5)]
    for base, ink, seed, n in layers:
        rng = np.random.default_rng(seed)
        h = np.zeros(COLS)
        for _ in range(round(n * COLS / SC)):
            p = rng.uniform(-0.05, 1.05)
            if abs(p - 0.5) < 0.18 and base < 0.75:
                p += 0.3 * np.sign(p - 0.5 + 1e-3)
            w = rng.uniform(0.07, 0.16)
            h = np.maximum(h, rng.uniform(0.12, 0.3) * np.clip(1 - np.abs(u - p) / w, 0, 1) ** 1.2)
        top = (base - h - 0.015 * fbm(u * 3, seed)) * ROWS
        s.ridge(top, ink)
        for c in range(COLS):
            t = int(round(top[c]))
            for r in range(t + 1, ROWS):
                if s.ch[r, c] != " ":
                    continue
                depth = (r - t) / ROWS
                if base < 0.65 and r - t <= 2 and h[c] > 0.18:
                    if rng.random() < 0.5:
                        s.put(r, c, ".", ink * 0.6)    # snow line
                elif rng.random() < 0.07 + depth * (1.6 if base > 0.8 else 0.7):
                    s.put(r, c, rng.choice([".", ":", "'", ","]), ink * 0.7)
    return s


def sea(s, night=False):
    s.part = "sky"
    horizon = int(ROWS * 0.64)
    if night:
        s.stars(240, 0, 0.6)
        moon_c = SC * 0.24
        s.circle(moon_c, ROWS * 0.24, 9, 0.55,
                 solid=lambda dx, dy: 0.15 if math.sin(dx * 9 + 1) * math.sin(dy * 7 + 2) > 0.55 else 0)
        glow_c = moon_c
    else:
        glow_c = SC * 0.32
        # setting sun: half a circle on the horizon
        for r in range(horizon - 6, horizon):
            for c in range(COLS):
                d = math.hypot((c - glow_c) / 13, (r - horizon) * 2 / 13)
                if abs(d - 1) < 0.09:
                    s.put(r, c, "-" if abs(c - glow_c) > 9 else "_", 0.5)
        for k, r in enumerate(range(horizon - 4, horizon, 2)):
            for c in range(int(glow_c - 9 + k * 2), int(glow_c + 10 - k * 2)):
                s.put(r, c, "=", 0.25)
    for r in range(horizon + 1, ROWS):    # the glow stays under the sun: sky layer
        depth = (r - horizon) / (ROWS - horizon)
        for c in range(COLS):
            if abs(c - glow_c) < 3 + depth * 9 and s.rng.random() < 0.55:
                s.put(r, c, s.rng.choice(["-", "=", "_"]), 0.45)
    s.part = "land"
    for c in range(COLS):
        s.put(horizon, c, "_", 0.5)
    for r in range(horizon + 1, ROWS):
        depth = (r - horizon) / (ROWS - horizon)
        for c in range(COLS):
            w = math.sin(c * (0.9 - depth * 0.55) + r * 1.7) + math.sin(c * 0.13 + r * 0.6)
            if w > 1.25 - depth * 0.9:
                s.put(r, c, "~", 0.28 + depth * 0.3)
    # a lighthouse on a rock, in view from every workspace
    lx, base = int(COLS * 0.55), horizon + 2
    rock = ["   ___/\\__", " _/  ..  :\\_", "/ ::  ..  ::\\"]
    tower = ["  /\\", " |==|", " |  |", " |[]|", " |  |", " |==|", " |  |"]
    for i, line in enumerate(tower):
        for j, ch in enumerate(line):
            if ch != " ":
                s.put(base - len(tower) + i, lx + j + 2, ch, 0.6)
    for i, line in enumerate(rock):
        for j, ch in enumerate(line):
            if ch != " ":
                s.put(base + i, lx + j - 2, ch, 0.6)
    return s


def forest(s):
    s.part = "sky"
    s.circle(SC * 0.15, ROWS * 0.18, 6, 0.45)
    s.part = "land"
    hill = (0.74 - 0.05 * fbm(u * 0.8, 42)) * ROWS
    s.ridge(hill, 0.35)
    rng = s.rng
    for depth, n, ink in [(0, 26, 0.3), (1, 18, 0.45), (2, 11, 0.62)]:
        for _ in range(round(n * COLS / SC)):
            c = int(rng.uniform(0, COLS))
            if 0.3 * COLS < c < 0.7 * COLS and depth < 2:
                continue
            ground = int(hill[min(c, COLS - 1)]) + depth * 3
            h = int(rng.uniform(5, 9) + depth * 3.5)
            for i in range(h):
                r = ground - h + i
                half = i // 2 + 1 if i < h - 1 else 0
                if i == h - 1:
                    s.put(r, c, "|", ink)
                    continue
                if i == 0:
                    s.put(r, c, "^", ink)
                    continue
                s.put(r, c - half, "/", ink)
                s.put(r, c + half, "\\", ink)
                for k in range(c - half + 1, c + half):
                    s.put(r, k, "*" if (k + r) % 3 == 0 else ".", ink * 0.7)
    # mist band
    for r in range(int(ROWS * 0.8), int(ROWS * 0.84)):
        for c in range(COLS):
            if rng.random() < 0.6:
                s.put(r, c, "-" if rng.random() < 0.7 else "~", 0.2)
    return s


def dunes(s):
    s.part = "sky"
    s.circle(SC * 0.8, ROWS * 0.14, 6, 0.5)
    for i in range(18):
        c = int(SC * 0.82 + 10 * math.cos(i / 18 * 2 * math.pi))
        r = int(ROWS * 0.14 + 5.5 * math.sin(i / 18 * 2 * math.pi))
        s.put(r, c, "'", 0.35)
    s.part = "land"
    for base, amp, ink, seed in [(0.62, 0.07, 0.3, 52), (0.74, 0.08, 0.45, 53), (0.88, 0.06, 0.6, 54)]:
        top = (base - amp * np.sin(u * 4.2 + seed) - amp * 0.3 * fbm(u * 0.5, seed)) * ROWS
        slope = np.gradient(top)
        dens = np.where(slope[None, :] > 0, 0.22, 0.05) + 0 * v[:, None]
        s.ridge(top, ink, fill_density=dens, fill_ink=ink * 0.7)
    # a caravan on the far crest
    crest = (0.62 - 0.07 * np.sin(u * 4.2 + 52) - 0.021 * fbm(u * 0.5, 52)) * ROWS
    for k in range(4):
        c = int(COLS * 0.2) + k * 4
        r = int(crest[c]) - 1
        s.put(r, c, "m", 0.5)
        s.put(r, c + 1, ",", 0.5)
    return s


def tree(s):
    s.part = "land"
    hill_top = ROWS * 0.7
    top = hill_top + ((u - 0.5) * 4) ** 2 * 1.4
    top = np.minimum(top, ROWS - 2)
    s.ridge(top, 0.45)
    for c in range(COLS):
        for r in range(int(top[c]) + 1, ROWS):
            if s.rng.random() < 0.18:
                s.put(r, c, s.rng.choice([",", "'", "`", "."]), 0.35)
    # a lone tree: trunk + recursive branches drawn on a fine canvas
    img = Image.new("L", (COLS * 4, ROWS * 4), 0)
    d = ImageDraw.Draw(img)
    rng = s.rng

    def branch(x, y, ang, length, width, depth):
        x2 = x + length * math.cos(ang)
        y2 = y - length * math.sin(ang)
        d.line([(x, y), (x2, y2)], fill=255, width=max(1, round(width)))
        if depth == 0:
            for _ in range(3):
                ex, ey = x2 + rng.normal(0, 5), y2 + rng.normal(0, 3)
                d.ellipse([ex - 6, ey - 3, ex + 6, ey + 3], fill=70)
            return
        k = 3 if depth > 4 and rng.random() < 0.3 else 2
        for i in range(k):
            da = (i - (k - 1) / 2) * 0.62 + rng.normal(0, 0.15)
            branch(x2, y2, ang + da, length * rng.uniform(0.66, 0.8), width * 0.66, depth - 1)

    tc = COLS // 2
    branch(tc * 4, int(top[tc] * 4), math.pi / 2 + 0.05, 30, 7, 7)
    small = np.asarray(img.resize((COLS, ROWS), Image.BOX), dtype=float) / 255
    m = small > 0.04
    wood = small > 0.5
    s.fill(m & ~wood, small * 2.2, 0.48)
    if s.drawing():
        s.ch[wood] = "#"
        s.ink[wood] = 0.6
    # falling leaves, frozen mid-air
    for _ in range(14):
        c = int(rng.normal(tc - 10, 14)); r = int(rng.uniform(ROWS * 0.45, ROWS * 0.7))
        if s.ch[min(max(r, 0), ROWS - 1), min(max(c, 0), COLS - 1)] == " ":
            s.put(r, c, rng.choice(["~", "'", ","]), 0.4)
    return s


def city(s):
    s.part = "sky"
    s.stars(200, 0, 0.55)
    s.circle(SC * 0.82, ROWS * 0.18, 6, 0.55,
             solid=lambda dx, dy: 0.45 if (dx - 0.5) ** 2 + dy ** 2 > 0.8 else 0)
    s.part = "land"
    rng = s.rng
    c = 0
    while c < COLS:
        w = int(rng.integers(6, 15))
        far = rng.random() < 0.4
        h = int(rng.integers(5, 13) if far else rng.integers(8, 20))
        if 0.33 * COLS < c < 0.62 * COLS:
            h = min(h, 9)
        base = ROWS - 1
        topr = base - h
        ink = 0.35 if far else 0.55
        for r in range(topr, base + 1):
            s.put(r, c, "|", ink)
            s.put(r, c + w - 1, "|", ink)
            for k in range(c + 1, c + w - 1):
                if r == topr:
                    s.put(r, k, "_", ink)
                elif (r - topr) % 2 == 0 and (k - c) % 2 == 0:
                    s.put(r, k, "#" if rng.random() < 0.18 else ".", ink * (1.1 if rng.random() < 0.18 else 0.6))
        if rng.random() < 0.3:
            s.put(topr - 1, c + w // 2, "|", ink)
            s.put(topr - 2, c + w // 2, "'", ink)
        c += w + int(rng.integers(0, 3))
    return s


SCENES = {  # name: (scene, kwargs, seed, title)
    "day-1-mountains": (mountains, {}, 11, "mountains"),
    "day-2-sea": (sea, {}, 31, "lighthouse"),
    "day-3-forest": (forest, {}, 41, "forest"),
    "day-4-dunes": (dunes, {}, 51, "dunes"),
    "day-5-tree": (tree, {}, 61, "tree"),
    "night-1-city": (city, {}, 71, "city"),
    "night-2-moon": (sea, {"night": True}, 32, "moon"),
    "night-3-stars": (mountains, {"night": True}, 12, "milky way"),
}


def paper(seed):
    rng = np.random.default_rng(seed)
    base = np.full((H, W), 243.0)
    mott = rng.normal(0, 1, (H // 12, W // 12))
    mott = np.asarray(Image.fromarray(((mott * 20) + 128).clip(0, 255).astype(np.uint8)).resize((W, H), Image.BICUBIC), float)
    base += (mott - 128) / 20 * 1.1
    base += rng.normal(0, 2.6, (H, W))
    yy, xx = np.mgrid[0:H, 0:W]
    vig = ((xx - W / 2) / (W / 2)) ** 2 + ((yy - H / 2) / (H / 2)) ** 2
    base -= vig * 6
    img = Image.fromarray(base.clip(0, 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    for _ in range(140):                    # paper fibres
        x, y = rng.uniform(0, W), rng.uniform(0, H)
        a = rng.uniform(0, math.pi)
        pts = []
        for k in range(8):
            a += rng.normal(0, 0.35)
            x += math.cos(a) * 4
            y += math.sin(a) * 4
            pts.append((x, y))
        d.line(pts, fill=int(rng.uniform(205, 222)), width=1)
    return img.filter(ImageFilter.GaussianBlur(0.4))


def typed(sheet, seed, draw, colour):
    """Type the sheet's characters with draw.text; colour(ink) gives the fill."""
    font = ImageFont.truetype(FONT, 20)
    rng = np.random.default_rng(seed + 1)
    for r in range(ROWS):
        for c in range(COLS):
            ch = sheet.ch[r, c]
            if ch == " ":
                continue
            ink = sheet.ink[r, c] * rng.uniform(0.82, 1.08)
            draw.text((c * CW + rng.normal(0, 0.35), r * CH + rng.normal(0, 0.35)), ch, font=font, fill=colour(ink))


def layer(fn, kw, seed, want, width):
    grid(width)
    sheet = Sheet(seed)
    sheet.want = want
    fn(sheet, **kw)
    return sheet


OUT.mkdir(parents=True, exist_ok=True)
names = {}
for i, (name, (fn, kw, seed, title)) in enumerate(SCENES.items()):
    sky = layer(fn, kw, seed, "sky", FAR_W)
    far = paper(100 + i)
    typed(sky, 100 + i, ImageDraw.Draw(far), lambda ink: int(240 - ink * (240 - 30)))
    far.convert("RGB").save(OUT / f"{name}.far.png", optimize=True)
    # Near: graphite with the ink as alpha; over paper it lands on the same greys.
    land = layer(fn, kw, seed, "land", NEAR_W)
    alpha = Image.new("L", (W, H), 0)
    typed(land, 100 + i, ImageDraw.Draw(alpha), lambda ink: int(min(ink, 1) * 210 / 213 * 255))
    near = Image.new("RGBA", (W, H), (30, 30, 30, 0))
    near.putalpha(alpha)
    near.save(OUT / f"{name}.near.png", optimize=True)
    names[name] = title
    print(name, flush=True)
(OUT / "titles").write_text("".join(f"{k}\t{v}\n" for k, v in names.items()))
