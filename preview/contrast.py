"""Measure text contrast in the harness screenshots written by `shoot.mjs` (contrast-* scenes).

For every text run: background = the brightest 2% of pixels under its box in the text-free shot
(the worst case for light text); text colour = the brightest pixel inside the box in the normal shot
(glyph cores are fully covered). Reports runs below WCAG AA (4.5:1, or 3:1 for large text).
Usage: python preview/contrast.py <shots folder>
"""
import json
import re
import sys
from pathlib import Path

from PIL import Image


def lum(rgb):
    def ch(c):
        c = c / 255
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    r, g, b = rgb[:3]
    return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)


def main(folder):
    worst = []
    for meta in sorted(Path(folder).glob("contrast-*.json")):
        name = meta.stem
        shot = Image.open(meta.with_suffix(".png")).convert("RGB")
        bare = Image.open(meta.with_name(f"{name}-notext.png")).convert("RGB")
        fails = 0
        runs = json.loads(meta.read_text(encoding="utf8"))
        for run in runs:
            if "ow-sr-only" in (run["cls"] or ""):
                continue
            box = (run["x"], run["y"], run["x"] + max(1, run["w"]), run["y"] + max(1, run["h"]))
            bg = sorted(lum(p) for p in bare.crop(box).get_flattened_data())
            if not bg:
                continue
            glyphs = [lum(p) for p in shot.crop(box).get_flattened_data()]
            css = [float(v) for v in re.findall(r"[\d.]+", run["color"])[:3]]
            if run["color"].startswith("color(srgb"):  # color-mix() results come back as 0..1
                css = [v * 255 for v in css]
            if lum(css) >= bg[len(bg) // 2]:  # light text: worst case is the brightest background
                fg, back = max(glyphs), bg[max(0, int(len(bg) * 0.98) - 1)]
            else:  # dark text on a light fill: worst case is the darkest background
                fg, back = min(glyphs), bg[int(len(bg) * 0.02)]
            ratio = (max(fg, back) + 0.05) / (min(fg, back) + 0.05)
            large = run["size"] >= 24 or (run["size"] >= 18.66 and run["weight"] >= 700)
            need = 3.0 if large else 4.5
            if not run.get("disabled"):
                worst.append((ratio, name, run["text"]))
            if ratio < need and run.get("disabled"):
                print(f"  ({ratio:.1f}:1 disabled control, exempt) {name}: {run['text']!r}")
                continue
            if ratio < need:
                fails += 1
                print(f"  LOW {ratio:4.1f}:1 (needs {need}) {name}: {run['text']!r} [{run['cls']}]")
        print(f"{name}: {len(runs)} text runs, {fails} below AA")
    worst.sort()
    print("lowest five:", ", ".join(f"{r:.1f}:1 {t!r} ({n})" for r, n, t in worst[:5]))


if __name__ == "__main__":
    main(sys.argv[1])
