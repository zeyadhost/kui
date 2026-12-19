#!/usr/bin/env python3
"""Build Wat's notebook atlases from the pinned Shantell, Geist and Marks files."""

import argparse
import hashlib
import json
import struct
from pathlib import Path

from PIL import Image, ImageFont, features
from PIL import __version__ as pillow_version

DIR = Path(__file__).resolve().parents[1] / "assets/fonts/wat"
SOURCE = json.loads((DIR / "source.json").read_text())
SIZE = SOURCE["atlas"]["size"]
BASELINE = SOURCE["atlas"]["baseline"]
LINE = SOURCE["atlas"]["line_height"]

# ASCII and the punctuation Wat uses. The marks below come from Wat's own drawn
# symbol font, because neither Shantell nor Geist has those keyboard arrows.
CODEPOINTS = [
    *range(0x20, 0x7F),
    0xB0, 0xB7, 0xD7,
    0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x2212,
]
MARK_CODEPOINTS = [
    0x2192, 0x2190, 0x2194, 0x21E1, 0x21E3, 0x21E2, 0x21B5, 0x23CE, 0x21B3,
    0x276F, 0x279C, 0x2713, 0x2714, 0x2717, 0x2718, 0x2715, 0x2716, 0x2248,
    0x2260, 0x2264, 0x2265, 0x2318, 0x2325, 0x2303, 0x21E7, 0x25CF, 0x25CB,
    0x25B6, 0x25B2, 0x26A0,
]
ALL = CODEPOINTS + [cp for cp in MARK_CODEPOINTS if cp not in CODEPOINTS]


def checked(name, expected):
    path = DIR / name
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise SystemExit(f"{name}: checksum does not match source.json")
    return path


def load(path, weight, informality=0):
    font = ImageFont.truetype(str(path), SIZE, layout_engine=ImageFont.Layout.BASIC)
    try:
        axes = font.get_variation_axes()
    except OSError:
        axes = []
    if axes:
        values = []
        for axis in axes:
            name = axis["name"].decode("ascii", "replace").lower()
            if name == "weight":
                values.append(weight)
            elif name == "informality":
                values.append(informality)
            else:
                values.append(axis["default"])
        font.set_variation_by_axes(values)
    return font


def mask(font, char):
    advance = round(font.getlength(char))
    image, (left, top) = font.getmask2(char, mode="L", anchor="ls")
    glyph = Image.frombytes("L", image.size, bytes(image))
    bbox = glyph.getbbox()
    if bbox:
        glyph = glyph.crop(bbox)
        left += bbox[0]
        top += bbox[1]
    else:
        glyph = Image.new("L", (0, 0))
        left = top = 0
    return glyph, left, top, advance


def pack(base, weight, informality=0):
    base_font = load(base, weight, informality)
    mark_weight = 700 if weight >= 650 else 600 if weight >= 550 else 400
    marks_font = load(DIR / f"marks-{mark_weight}.woff2", 400)
    records = bytearray()
    pixels = bytearray()
    for code in ALL:
        char = chr(code)
        source = marks_font if code in MARK_CODEPOINTS else base_font
        glyph, left, top, advance = mask(source, char)
        if (code in MARK_CODEPOINTS or not char.isspace()) and not glyph.height:
            raise SystemExit(f"U+{code:04X}: no glyph")
        if glyph.height and not 0 <= BASELINE + top <= BASELINE + top + glyph.height <= LINE:
            raise SystemExit(
                f"U+{code:04X}: {glyph.height}px glyph does not fit {LINE}px line "
                f"at baseline {BASELINE}"
            )
        records.extend(
            struct.pack(
                "<HHBBbbB", code, len(pixels),
                glyph.width, glyph.height, left, top, advance,
            )
        )
        pixels.extend(glyph.tobytes())
    return (
        struct.pack("<HBB", len(ALL), BASELINE, LINE)
        + records
        + pixels
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare with existing atlases")
    args = parser.parse_args()
    if pillow_version != SOURCE["atlas"]["pillow"]:
        raise SystemExit(f"Pillow {SOURCE['atlas']['pillow']} required, found {pillow_version}")
    if features.version("freetype2") != SOURCE["atlas"]["freetype"]:
        raise SystemExit(
            f"FreeType {SOURCE['atlas']['freetype']} required, "
            f"found {features.version('freetype2')}"
        )

    shantell = checked(
        SOURCE["families"]["ShantellSans"]["file"],
        SOURCE["families"]["ShantellSans"]["sha256"],
    )
    geist = checked(
        SOURCE["families"]["GeistMono"]["file"],
        SOURCE["families"]["GeistMono"]["sha256"],
    )
    marks = {
        name: checked(name, digest)
        for name, digest in SOURCE["families"]["WatMarks"]["files"].items()
    }
    # A title atlas uses Shantell's Informality axis. The regular and semibold
    # atlases keep it at zero, as upstream's own interface guidance does.
    for name, base, weight, infm in (
        ("sans-regular.atlas", shantell, 400, 0),
        ("sans-semibold.atlas", shantell, 600, 0),
        ("sans-title.atlas", shantell, 650, 40),
    ):
        data = pack(base, weight, infm)
        path = DIR / name
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f"atlas differs: {path}")
        else:
            path.write_bytes(data)

    for name, weight in (("mono-regular.atlas", 400), ("mono-semibold.atlas", 600)):
        data = pack(geist, weight)
        path = DIR / name
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f"atlas differs: {path}")
        else:
            path.write_bytes(data)


if __name__ == "__main__":
    main()