#!/usr/bin/env python3
"""Inspect or extract a kui home image offline. The input is always read-only."""
import argparse
import os
from pathlib import Path
import struct
import sys
import zlib

MARKER = b"kui-home-volume-v1\n"


class Tree(dict):
    def __init__(self):
        super().__init__()
        self.aliases = {}


def entries(payload, v2=False, source=None, end=0, room=0):
    """Validate every name, including hard links, before touching the host."""
    files = Tree()
    offset = 0
    used = set()

    def take(n):
        nonlocal offset
        if offset + n > len(payload):
            raise ValueError("short directory record")
        offset += n
        return payload[offset - n:offset]

    def path(length):
        name = take(length).decode("utf-8")
        parts = name.split("/")
        if (length >= 256 or parts[:2] != ["", "home"] or len(parts) < 3 or name in files
                or any(p in ("", ".", "..") or len(p.encode()) > 64
                       or any(ord(c) < 32 for c in p) for p in parts[2:])):
            raise ValueError("invalid or duplicate path")
        return name

    while offset < len(payload):
        mode, _, _, plen, size = struct.unpack("<5I", take(20))
        aliases = struct.unpack("<3qI", take(28))[3] if v2 else 0
        kind = mode & ~0o777
        if (size > 16 * 1024 ** 2 or len(files) + 1 + aliases > 1024 or aliases > 63
                or (aliases and kind != 0o100000) or kind not in (0o40000, 0o100000, 0o120000)
                or (kind == 0o40000 and size) or (kind == 0o120000 and (not v2 or not 0 < size < 256))):
            raise ValueError("invalid file type, count or size")
        name = path(plen)
        blocks = []
        if v2:
            for _ in range(size // 4096):
                index, checksum = struct.unpack("<II", take(8))
                if source is None or index in used or index >= room // 4096:
                    raise ValueError("invalid or overlapping block")
                used.add(index)
                source.seek(end - (index + 1) * 4096)
                block = source.read(4096)
                if len(block) != 4096 or zlib.crc32(block) != checksum:
                    raise ValueError("block checksum mismatch")
                blocks.append(block)
        data = b"".join(blocks) + take(size - len(blocks) * 4096)
        # A guest symlink is always recovered as inert text, never a host link.
        if kind == 0o120000 and "\0" in data.decode("utf-8"):
            raise ValueError("invalid symlink target")
        files[name] = None if kind == 0o40000 else data
        for _ in range(aliases):
            alias = path(take(1)[0])
            files[alias] = data
            files.aliases[alias] = name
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
                capacity = min(span - 1, 262144 if magic == b"KUIHOME3" else 16384) * 512
                if (magic not in (b"KUIHOME1", b"KUIHOME2", b"KUIHOME3") or not gen or gen % 2 != slot
                        or length > capacity):
                    raise ValueError("invalid header")
                payload = source.read(length)
                if len(payload) != length or zlib.crc32(payload, zlib.crc32(header[:20])) != crc:
                    raise ValueError("checksum mismatch")
                end = (2 + slot * span) * 512 + capacity
                valid[gen] = entries(payload, magic != b"KUIHOME1", source, end, capacity - length)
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
        if path in files.aliases:
            continue
        if data is None:
            output.mkdir(mode=0o700)
        else:
            with output.open("xb") as f:
                os.fchmod(f.fileno(), 0o600)
                f.write(data)
    for alias, source in files.aliases.items():
        os.link(destination / source[len("/home/"):], destination / alias[len("/home/"):],
                follow_symlinks=False)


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
