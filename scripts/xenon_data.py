"""Create the isolated FAT32 data partition in a new Xenon image."""
import struct
import subprocess
from pathlib import Path

START = 262144
SECTORS = 131072
ROOT_SECTORS = 16
SIZE = 512


def add_data_partition(image: Path):
    # Only extend the fresh, single-partition image from package-xenon.py.
    if not image.is_file() or image.stat().st_size != START * SIZE:
        raise ValueError("Expected a fresh 128 MiB Xenon image")
    with image.open("r+b") as disk:
        mbr = bytearray(disk.read(SIZE))
        if (mbr[510:] != b"\x55\xaa" or any(mbr[462:510])
                or struct.unpack_from("<II", mbr, 454) != (2048, START - 2048)):
            raise ValueError("Unexpected Xenon partition layout")
        mbr[462:470] = bytes.fromhex("00 fe ff ff 0c fe ff ff")
        struct.pack_into("<II", mbr, 470, START, SECTORS)
        disk.seek(0)
        disk.write(mbr)
        disk.truncate((START + SECTORS) * SIZE)

    subprocess.run(["mkfs.fat", "-F", "32", "-s", "1", "-S", "512", "-R", "64",
                    "-h", str(START), "--offset", str(START), "-n", "KUI_DATA",
                    image, str(SECTORS // 2)], check=True)
    with image.open("r+b") as disk:
        def read(page):
            disk.seek((START + page) * SIZE)
            return bytearray(disk.read(SIZE))

        def write(page, data):
            disk.seek((START + page) * SIZE)
            disk.write(data)

        boot = read(0)
        if (struct.unpack_from("<III", boot, 28) != (START, SECTORS, 1008)
                or boot[71:82] != b"KUI_DATA   " or read(6) != boot):
            raise ValueError("Unexpected data volume geometry")
        # Preallocate a contiguous root so journal replay can never target
        # arbitrary file contents. Reserve sectors 8-55 for kui metadata.
        table = read(64)
        if table != read(1072) or any(table[12:]) or any(read(8)):
            raise ValueError("Expected an empty FAT32 volume")
        for cluster in range(2, ROOT_SECTORS + 2):
            nxt = cluster + 1 if cluster < ROOT_SECTORS + 1 else 0x0fffffff
            struct.pack_into("<I", table, cluster * 4, nxt)
        for page in (64, 1072):
            write(page, table)
        for page in (1, 7):
            info = read(page)
            struct.pack_into("<II", info, 488, SECTORS - 2080 - ROOT_SECTORS, ROOT_SECTORS + 2)
            write(page, info)
        write(8, b"KUIDATA1" + boot[67:71] + bytes(500))
        write(9, bytes(SIZE))
