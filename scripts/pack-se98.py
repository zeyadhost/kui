#!/usr/bin/env python3
"""Convert the approved native PNG pairs to an external Compact boot module."""
import csv
import hashlib
import shutil
import struct
import subprocess
import sys
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[1] / "assets/icons/se98"


def pack():
    with (SOURCE / "origins.tsv").open() as manifest:
        rows = list(csv.DictReader(manifest, delimiter="\t"))
    if len(rows) != 130 or len({r["file"] for r in rows}) != len(rows):
        raise ValueError("expected 65 distinct SE98 pairs")
    result = bytearray(b"KUIICON1")
    for index, size in enumerate((16, 32)):
        for slot, row in enumerate(rows[index::2]):
            path = SOURCE / row["file"]
            if path.is_symlink() or not path.resolve().is_relative_to(SOURCE):
                raise ValueError(f"expected a resolved source: {path}")
            data = path.read_bytes()
            if (row["actions"] != rows[2 * slot]["actions"] or int(row["size"]) != size
                    or data[16:24] != struct.pack(">II", size, size)
                    or hashlib.sha256(data).hexdigest() != row["sha256"]):
                raise ValueError(f"invalid sprite at {slot}: {path}")
            pixels = subprocess.check_output([shutil.which("magick") or "convert", str(path),
                                              "-depth", "8", "rgba:-"])
            if len(pixels) != size * size * 4 or not any(pixels[3::4]):
                raise ValueError(f"invalid RGBA sprite: {path}")
            result.extend(pixels)
    return result


if __name__ == "__main__":
    Path(sys.argv[1]).write_bytes(pack())
