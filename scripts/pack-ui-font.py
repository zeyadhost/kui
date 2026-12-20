#!/usr/bin/env python3
"""Build the Compact UI glyph atlases from the pinned Inter release."""

import argparse
import hashlib
import json
import struct
from pathlib import Path

from PIL import Image, ImageFont, features
from PIL import __version__ as pillow_version

SIZE = 13
BASELINE = 12
CODEPOINTS = [*range(0x20, 0x7F), 0xB0, 0xB7, 0xD7,
              0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x2212]
ATLAS_DIR = Path(__file__).resolve().parents[1] / "assets/fonts/compact-ui"
SOURCE = json.loads((ATLAS_DIR / "source.json").read_text())


def pack(source, weight):
    font = ImageFont.truetype(str(source), SIZE, layout_engine=ImageFont.Layout.BASIC)
    # The pinned file has optical size and weight axes, in that order.
    font.set_variation_by_axes([14, weight])
    digit_width = max(round(font.getlength(char)) for char in "0123456789")
    records = bytearray()
    pixels = bytearray()

    for code in CODEPOINTS:
        char = chr(code)
        advance = round(font.getlength(char))
        mask, (left, top) = font.getmask2(char, mode="L", anchor="ls")
        glyph = Image.frombytes("L", mask.size, bytes(mask))
        bbox = glyph.getbbox()
        if bbox:
            glyph = glyph.crop(bbox)
            left += bbox[0]
            top += bbox[1]
        else:
            glyph = Image.new("L", (0, 0))
            left = top = 0
        if "0" <= char <= "9":
            left += (digit_width - advance) // 2
            advance = digit_width
        if glyph.height and not 0 <= BASELINE + top <= BASELINE + top + glyph.height <= 16:
            raise ValueError(f"U+{code:04X} does not fit the 16px line at baseline {BASELINE}")
        records.extend(struct.pack("<HHBBbbB", code, len(pixels),
                                   glyph.width, glyph.height, left, top, advance))
        pixels.extend(glyph.tobytes())

    # Header: count, pixels above the baseline, and nominal line height.
    return struct.pack("<HBB", len(CODEPOINTS), BASELINE, 16) + records + pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=f"Source: {SOURCE['source']}")
    parser.add_argument("source", type=Path, help="InterVariable.ttf from Inter v4.1")
    parser.add_argument("--out-dir", type=Path, default=ATLAS_DIR)
    parser.add_argument("--check", action="store_true", help="compare with existing atlases")
    args = parser.parse_args()

    if hashlib.sha256(args.source.read_bytes()).hexdigest() != SOURCE["sha256"]:
        parser.error("source is not the pinned Inter v4.1 InterVariable.ttf")
    if pillow_version != SOURCE["pillow"] or features.version("freetype2") != SOURCE["freetype"]:
        parser.error(f"reproducible builds require Pillow {SOURCE['pillow']} with FreeType {SOURCE['freetype']}")

    args.out_dir.mkdir(parents=True, exist_ok=True)
    for name, weight in (("regular", 400), ("semibold", 600)):
        path = args.out_dir / f"{name}.atlas"
        data = pack(args.source, weight)
        if args.check:
            if path.read_bytes() != data:
                parser.error(f"atlas differs: {path}")
        else:
            path.write_bytes(data)


if __name__ == "__main__":
    main()
