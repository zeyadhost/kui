#!/usr/bin/env python3
"""Create a separate kui home volume. Never resize or replace an existing file."""
import argparse
import os
from pathlib import Path
import tempfile

MAGIC = b"kui-home-volume-v1\n"


def prepare(path, size):
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        with tempfile.NamedTemporaryFile(dir=path.parent) as f:
            f.write(MAGIC)
            f.truncate(size)
            f.flush()
            os.fsync(f.fileno())
            try:
                os.link(f.name, path)
            except FileExistsError:
                pass
    if not path.is_file() or path.stat().st_size < 4096 * 512:
        raise SystemExit(f"Invalid home disk {path}")
    with path.open("rb") as f:
        if f.read(len(MAGIC)) != MAGIC:
            raise SystemExit(f"Not a kui home volume: {path}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, nargs="?", default=Path("build/home.img"))
    parser.add_argument("--mib", type=int, default=4, choices=range(2, 257), metavar="2..256")
    args = parser.parse_args()
    prepare(args.output, args.mib * 1024 * 1024)
