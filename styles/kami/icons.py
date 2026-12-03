#!/usr/bin/env python3
"""Grey icon themes for kami and yoru: Papirus with every colour turned to its
grey (Rec. 709 luminance), so app icons sit in the paper look like the bar's.

  Kami  <- Papirus-Light (dark symbolic glyphs) over grey Papirus
  Yoru  <- Papirus-Dark (light symbolic glyphs); what it shares with Papirus
           links into Kami instead of being converted twice

Writes to ~/.local/share/icons/{Kami,Yoru}; rerun after a Papirus update.
"""
import os
import re
import shutil
import subprocess
from pathlib import Path

SRC = Path("/usr/share/icons")
BASE = (SRC / "Papirus").resolve()
OUT = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "icons"

# Only colours in paint properties: ids in url(#abc) or href="#abc" stay put.
PAINT = re.compile(
    r"((?:fill|stroke|stop-color|flood-color|lighting-color|color)\s*[:=]\s*[\"']?)"
    r"#([0-9a-fA-F]{6}|[0-9a-fA-F]{3})\b")


def grey(m):
    h = m.group(2)
    if len(h) == 3:
        h = "".join(c * 2 for c in h)
    r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
    v = round(0.2126 * r + 0.7152 * g + 0.0722 * b)
    return f"{m.group(1)}#{v:02x}{v:02x}{v:02x}"


def put(src, dst):
    if src.suffix == ".svg":
        dst.write_text(PAINT.sub(grey, src.read_text(errors="replace")))
    else:
        shutil.copyfile(src, dst)


def build(theme, name, title, shared=None):
    """Mirror theme into OUT/name. A link stays a link when its target is in the
    theme or in a tree already being mirrored; a link into `shared` (another
    built theme's map) points there; any other link is made real. Returns
    {resolved source path: output path}."""
    root = (SRC / theme).resolve()
    dst_root = OUT / name
    if dst_root.exists():
        shutil.rmtree(dst_root)
    made = {}
    mounts = [(root, dst_root)]

    def link_for(real, at):
        for src, dst in mounts:
            if real.is_relative_to(src):
                return os.path.relpath(dst / real.relative_to(src), at)
        if shared and real in shared:
            return os.path.relpath(shared[real], at)
        return None

    def walk(src, dst):
        dst.mkdir(parents=True, exist_ok=True)
        made[src] = dst
        for entry in sorted(src.iterdir()):
            out = dst / entry.name
            if entry.name == "icon-theme.cache":
                continue
            if entry.is_symlink():
                real = entry.resolve()
                if not real.exists():
                    continue
                target = link_for(real, dst)
                if target is not None:
                    out.symlink_to(target)
                    continue
                if real.is_dir():
                    mounts.append((real, out))
                entry = real
            if entry.is_dir():
                walk(entry.resolve(), out)
            elif entry.name == "index.theme":
                text = entry.read_text()
                text = re.sub(r"(?m)^Name=.*$", f"Name={title}", text, count=1)
                text = re.sub(r"(?m)^Comment=.*$", "Comment=Papirus in greys, for yamato's kami", text, count=1)
                out.write_text(text)
            elif entry.is_file():
                put(entry, out)
                made[entry.resolve()] = out

    walk(root, dst_root)
    if shutil.which("gtk-update-icon-cache"):
        subprocess.run(["gtk-update-icon-cache", "-qf", str(dst_root)], check=False)
    return made


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    kami = build("Papirus-Light", "Kami", "Kami")
    build("Papirus-Dark", "Yoru", "Yoru", shared={k: v for k, v in kami.items() if k.is_relative_to(BASE)})
    print(f"{OUT}/Kami, {OUT}/Yoru")
