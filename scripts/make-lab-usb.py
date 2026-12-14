#!/usr/bin/env python3
"""Create a fresh, file-backed UEFI lab image. Never open a host device for writing."""
import argparse
import hashlib
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

START = 2048
SECTORS = 131072
LOG_BYTES = 16 * 65536
PLACEHOLDER = b"wifi-log-layout=" + b"0" * 64


def create(root, output, timeout="no", default_entry=1):
    # Allocate KUIBOOT.LOG first, directly after the single root cluster.
    # Keep its FAT chain, directory entry and size immutable across boots.
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        fat = tmp / "fat.img"
        with fat.open("xb") as f:
            f.truncate(SECTORS * 512)
        subprocess.run(["mkfs.fat", "-F", "32", "-s", "1", "-n", "KUI-LOG",
                        "-h", str(START), fat], check=True)
        log = tmp / "KUIBOOT.LOG"
        log.write_bytes(bytes(LOG_BYTES))
        subprocess.run(["mcopy", "-i", fat, log, "::/"], check=True)
        source = (root / "boot/limine/limine.conf").read_text()
        entry = source[source.index("/kui (8260 probe)"):].split("\n/", 1)[0].strip()
        entries = []
        for label, flag in [("probe", ""), ("wpa2", " wifi-wpa2=prompt")]:
            entries.append(entry.replace("(8260 probe)", f"(8260 {label})").replace(
                "intel-wifi=probe", f"intel-wifi=probe{flag} wifi-log=volume {PLACEHOLDER.decode()}"))
        cfg = tmp / "limine.conf"
        cfg.write_text(f"timeout: {timeout}\ndefault_entry: {default_entry}\n\n" + "\n\n".join(entries) + "\n")
        boot = tmp / "boot"
        boot.mkdir()
        for src in (root / "boot").iterdir():
            if src.is_file():
                shutil.copyfile(src, boot / src.name)
        # Keep all the notices and corresponding source shipped on the ISO.
        sources = [root / f"{kind}-source" for kind in ("firmware", "font", "icon", "userspace")]
        subprocess.run(["mcopy", "-s", "-i", fat, cfg, boot, root / "EFI",
                        *sources, "::/"], check=True)

        image = tmp / "lab.img"
        with image.open("xb") as f:
            f.truncate((SECTORS + 2 * START) * 512)
        subprocess.run(["sfdisk", "--quiet", image], input=(
            f"label: gpt\nstart={START}, size={SECTORS}, type=U\n").encode(), check=True)
        # Pin the generated partition table, FAT geometry, allocation tables
        # and root directory. The placeholder lives in file data outside them.
        data = bytearray(fat.read_bytes())
        reserved = struct.unpack_from("<H", data, 14)[0]
        fat_size = struct.unpack_from("<I", data, 36)[0]
        first = (reserved + 2 * fat_size + 1) * 512
        fat1 = data[reserved*512:(reserved+fat_size)*512]
        fat2 = data[(reserved+fat_size)*512:first-512]
        directory = data[first-512:first]
        chain = struct.unpack_from("<2049I", fat1, 2 * 4)
        if (data[11:17] != bytes([0, 2, 1, 32, 0, 2]) or not 1009 <= fat_size <= 1024
                or struct.unpack_from("<I", data, 44)[0] != 2 or fat1 != fat2
                or chain[0] < 0x0ffffff8 or chain[-1] < 0x0ffffff8
                or chain[1:-1] != tuple(range(4, 2051))
                or directory[32:44] != b"KUIBOOT LOG " or directory[52:54] != bytes(2)
                or struct.unpack_from("<HI", directory, 58) != (3, LOG_BYTES)
                or any(data[first:first+LOG_BYTES])):
            raise ValueError("expected contiguous KUIBOOT.LOG in clusters 3 through 2050")
        with image.open("rb") as f:
            digest = hashlib.sha256(f.read(34 * 512) + data[:first]).hexdigest()
        if data.count(PLACEHOLDER) != 2:
            raise ValueError("unexpected lab entry count")
        data = data.replace(PLACEHOLDER, b"wifi-log-layout=" + digest.encode())
        with image.open("r+b") as f:
            f.seek(START * 512)
            f.write(data)
        with image.open("rb") as src, output.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        print(f"{output} created. Boot partition starts at LBA {START}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    create(Path("build/wifi-root"), args.output)
