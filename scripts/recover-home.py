#!/usr/bin/env python3
"""Inspect or extract a kui home image offline. The input is always read-only."""
import argparse
import os
from pathlib import Path
import struct
import sys
import zlib

MARKER = b"kui-home-volume-v1\n"


def entries(payload):
    """Validate the entire tree before creating any host files."""
    files = {}
    offset = 0
    while offset < len(payload):
        if offset + 20 > len(payload) or len(files) >= 256:
            raise ValueError("invalid directory record count or length")
        mode, _, _, plen, size = struct.unpack_from("<5I", payload, offset)
        offset += 20
        kind = mode & ~0o777
        if (plen >= 256 or size > 1024 ** 2 or offset + plen + size > len(payload)
                or kind not in (0o40000, 0o100000) or (kind == 0o40000 and size)):
            raise ValueError("invalid file type or size")
        name = payload[offset:offset + plen].decode("utf-8")
        offset += plen
        parts = name.split("/")
        if (parts[:2] != ["", "home"] or len(parts) < 3 or name in files
                or any(p in ("", ".", "..") or len(p.encode()) > 64
                       or any(ord(c) < 32 for c in p) for p in parts[2:])):
            raise ValueError("invalid or duplicate path")
        files[name] = None if kind == 0o40000 else payload[offset:offset + size]
        offset += size
    for path in files:
        parent = path.rsplit("/", 1)[0]
        if parent != "/home" and files.get(parent, False) is not None:
            raise ValueError("missing parent directory")
    return files


def snapshots(image):
    with image.open("rb") as source:
        sectors = os.fstat(source.fileno()).st_size // 512
        if sectors < 4096 or source.read(len(MARKER)) != MARKER:
            raise ValueError("not a kui home volume")
        span = (sectors - 1) // 2
        valid = {}
        for slot in (0, 1):
            source.seek((1 + slot * span) * 512)
            header = source.read(512)
            if header == bytes(512):
                print(f"Slot {slot} is empty")
                continue
            try:
                magic, gen, length, crc = struct.unpack_from("<8sQII", header)
                if (magic != b"KUIHOME1" or not gen or gen % 2 != slot
                        or length > min(span - 1, 8192) * 512):
                    raise ValueError("invalid header")
                payload = source.read(length)
                if len(payload) != length or zlib.crc32(payload, zlib.crc32(header[:20])) != crc:
                    raise ValueError("checksum mismatch")
                valid[gen] = entries(payload)
                print(f"Slot {slot} holds generation {gen} with {len(valid[gen])} entries")
            except (ValueError, struct.error) as error:
                print(f"Skipping slot {slot} ({error})", file=sys.stderr)
        if not valid:
            raise ValueError("no valid committed snapshot")
        return valid


def extract(files, destination):
    # Require a fresh private directory. Never reproduce guest privileges.
    destination.mkdir(mode=0o700)
    for path, data in sorted(files.items()):
        output = destination / path[len("/home/"):]
        if data is None:
            output.mkdir(mode=0o700)
        else:
            with output.open("xb") as f:
                os.fchmod(f.fileno(), 0o600)
                f.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--extract", type=Path, help="new directory to hold the recovered files")
    parser.add_argument("--generation", type=int, help="defaults to the newest intact snapshot")
    args = parser.parse_args()
    try:
        valid = snapshots(args.image)
        gen = max(valid) if args.generation is None else args.generation
        if gen not in valid:
            raise ValueError(f"generation {gen} is unavailable")
        print(f"Selected generation {gen}")
        for path, data in sorted(valid[gen].items()):
            print(f"{'dir' if data is None else len(data)!s:>8}  {path!r}")
        if args.extract:
            extract(valid[gen], args.extract)
    except (OSError, ValueError) as error:
        parser.exit(1, f"Recovery failed ({error})\n")


if __name__ == "__main__":
    main()
