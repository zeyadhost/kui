#!/usr/bin/env python3
"""Check the shipped RGB PNGs against a fresh Chrome render and write review thumbnails.
Use the renderer's dependencies plus fonttools and brotli for the embedded font metrics.
"""
import base64
import io
from pathlib import Path
import re
import runpy

from fontTools.ttLib import TTFont
from PIL import Image, ImageChops, ImageColor, PngImagePlugin

build = runpy.run_path(str(Path(__file__).with_name("social-preview.py")))
rgb = ImageColor.getrgb
# Field, SVG and headline, label. Check against solid pixels in each region.
COLORS = {"A": ("#172F33", "#F6FCFA", "#DFE9E8"),
          "B": ("#F7FAF9", "#172F33", "#475F62"),
          "C": ("#126864", "#F6FCFA", None)}
SCALES = (1, .25, .3955)


def metrics():
    css = (build["SITE"] / "fonts/type.css").read_text()
    ratios = {}
    for data in re.findall(r"data:font/woff2;base64,([A-Za-z0-9+/=]+)", css):
        font = TTFont(io.BytesIO(base64.b64decode(data)))
        em, os2 = font["head"].unitsPerEm, font["OS/2"]
        ratios[font["name"].getDebugName(1)] = (os2.sxHeight / em, os2.sCapHeight / em)
    # The specified Allo ratios are rounded to four decimal places.
    assert tuple(round(v, 4) for v in ratios["Allo Variable"]) == (.5459, .7275)
    return {"Allo": (.5459, .7275), "JetBrains Mono": ratios["JetBrains Mono"]}


def luminance(color):
    def linear(c):
        return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
    return sum(w * linear(c / 255) for w, c in zip((.2126, .7152, .0722), rgb(color)))


def check(key, stem, ratios):
    path = build["ASSETS"] / (stem + ".png")
    size = path.stat().st_size
    assert size <= 900_000, path
    im = Image.open(path)
    assert im.format == "PNG" and im.mode == "RGB" and im.size == (1280, 640), path
    assert "transparency" not in im.info and "srgb" in im.info, path
    fresh, dom = build["render"](key)
    assert dom["scale"] == 1 and not ImageChops.difference(im, fresh).getbbox(), path
    field, ink, muted = COLORS[key]
    assert im.getpixel((0, 0)) == rgb(field)
    diff = ImageChops.difference(im, Image.new("RGB", im.size, field))

    def row(name, region, color=None, style=None):
        bounds = diff.crop(region).getbbox()
        assert bounds, (key, name, "empty")
        l, t, r, b = bounds
        margins = (l + region[0], t + region[1], 1280 - r - region[0], 640 - b - region[1])
        assert all(a >= c for a, c in zip(margins, (64, 48, 64, 48))), (name, margins)
        contrast = sizes = "–"
        heights = ["–"] * 3
        if color:
            colors = im.crop(region).getcolors(maxcolors=1280 * 640)
            assert any(pixel == rgb(color) for _, pixel in colors), (name, color)
            lo, hi = sorted((luminance(field), luminance(color)))
            ratio = (hi + .05) / (lo + .05)
            assert ratio >= 4.5, (key, name, ratio)
            contrast = f"{ratio:.2f}:1"
        if style:
            px = [style["size"] * k for k in SCALES]
            assert all(v >= minimum for v, minimum in zip(px, (44, 11, 17.4))), px
            sizes = " / ".join(f"{v:.3f}".rstrip("0").rstrip(".") for v in px)
            x, cap = ratios[style["family"]]
            heights = [f"{v*x:.2f}/{v*cap:.2f}" for v in px]
        print("|", " | ".join([key + " " + name, f"{size:,}" if name == "mark" else "",
                               sizes, *heights, contrast, "/".join(map(str, margins))]), "|")

    if key == "C":
        assert dom["mark"]["box"] == [320, 191, 640, 257] and not dom["fonts"]
        assert diff.getbbox() == (320, 191, 960, 448)
        row("mark", (0, 0, 1280, 640), ink)
    else:
        assert dom["mark"]["box"] == [64, 56, 320, 128.5]
        assert dom["capture"]["box"] == [640, 152, 576, 324]
        assert diff.crop((600, 0, 1280, 640)).getbbox() == (40, 152, 616, 476)
        for strip in [(640, 152, 1216, 153), (640, 475, 1216, 476),
                      (640, 152, 641, 476), (1215, 152, 1216, 476)]:
            edge = im.crop(strip)
            assert edge.getcolors() == [(edge.width * edge.height, rgb("#BACDCC"))]
        assert im.getpixel((641, 153)) == rgb("#126864")
        h, label = dom["headline"], dom["label"]
        assert h["text"] == "Turns prompts\ninto windows." and label["text"] == "RUST X86-64 OS"
        assert h["box"][:2] == [64, 248] and h["line"] == 64 and h["box"][3] == 128
        assert label["box"][:2] == [64, 416] and label["tracking"] == .08 * 44
        assert h["size"] == 56 and label["size"] == 44 and h["weight"] == label["weight"] == "400"
        assert (h["family"], label["family"]) == ("Allo", "JetBrains Mono")
        assert set(dom["fonts"]) == set(ratios)
        row("mark", (0, 0, 600, 215), ink)
        row("headline", (0, 215, 600, 391), ink, h)
        row("label", (0, 391, 600, 640), muted, label)
        row("capture", (600, 0, 1280, 640))
    info = PngImagePlugin.PngInfo()
    info.add(b"sRGB", b"\x00")
    im.resize((320, 160), Image.Resampling.LANCZOS).save(path.with_stem(stem + "-320"), pnginfo=info)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable verification")
    fonts = metrics()
    print("| Ink | PNG bytes | Type 1280 / 320 / 506 | x/cap 1280 | x/cap 320 | x/cap 506 | Contrast | L/T/R/B |")
    print("|---|---:|---|---|---|---|---|---|")
    for variant, name in build["CARDS"].items():
        check(variant, name, fonts)
