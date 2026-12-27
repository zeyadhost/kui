#!/usr/bin/env python3
"""Pack the pinned X.Org helvR12 and helvB12 BDFs at native resolution."""

import argparse
import hashlib
import json
import struct
import tarfile
from pathlib import Path

DIRECTORY = Path(__file__).resolve().parents[1] / "assets/fonts/helvetica"
SOURCE = json.loads((DIRECTORY / "source.json").read_text())
CODES = [*range(32, 127), 0xb0, 0xb7, 0xd7, 0x2013, 0x2014, 0x2018, 0x2019,
         0x201c, 0x201d, 0x2022, 0x2026, 0x2212]


def pack(data):
    glyphs = {}
    for block in data.decode("ascii").split("\nSTARTCHAR ")[1:]:
        head, bitmap = block.split("\nBITMAP\n")
        props = dict(line.split(" ", 1) for line in head.splitlines()[1:])
        code = int(props["ENCODING"])
        if code not in CODES:
            continue
        advance = int(props["DWIDTH"].split()[0])
        w, h, left, bottom = map(int, props["BBX"].split())
        top = -bottom - h
        rows = bitmap.split("ENDCHAR")[0].splitlines()
        if len(rows) != h or not 0 <= 12 + top <= 12 + top + h <= 16:
            raise ValueError(f"Invalid bounds for U+{code:04X}")
        pixels = bytes(255 if int(row, 16) & (1 << (4 * len(row) - 1 - x)) else 0
                       for row in rows for x in range(w))
        glyphs[code] = (w, h, left, top, advance, pixels)

    records = bytearray(struct.pack("<HBB", len(CODES), 12, 16))
    pixels = bytearray()
    for code in CODES:
        if code not in glyphs:
            raise ValueError(f"Missing U+{code:04X}")
        *metrics, ink = glyphs[code]
        records.extend(struct.pack("<HHBBbbB", code, len(pixels), *metrics))
        pixels.extend(ink)
    return records + pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=SOURCE["source"])
    parser.add_argument("archive", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if hashlib.sha256(args.archive.read_bytes()).hexdigest() != SOURCE["sha256"]:
        parser.error("Expected the pinned X.Org archive")
    with tarfile.open(args.archive) as archive:
        for name, style in (("helvR12.bdf", "regular"), ("helvB12.bdf", "bold")):
            data = archive.extractfile(f"font-adobe-75dpi-1.0.4/{name}").read()
            if hashlib.sha256(data).hexdigest() != SOURCE["files"][name]:
                parser.error(f"Unexpected source for {name}")
            atlas = DIRECTORY / f"{style}.atlas"
            if args.check:
                if atlas.read_bytes() != pack(data):
                    parser.error(f"Atlas differs: {atlas}")
            else:
                atlas.write_bytes(pack(data))


if __name__ == "__main__":
    main()
