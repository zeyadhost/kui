#!/usr/bin/env python3
"""Create a fresh, file-backed UEFI lab image. Never open a host device for writing."""
import argparse
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import tempfile

START = 2048
SECTORS = 131072
LOG_BYTES = 16 * 65536
HOME_START = START + SECTORS
HOME_SECTORS = 8192
DESKTOP_FLAGS = "intel-wifi=desktop wifi-wpa2=prompt home=desktop-usb"


def verify_log(fat):
    # The compatibility test compares changes to just the occupied slot.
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


def create(root, output, timeout="no", default_entry=1, *, desktop=False):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        fat = tmp / "fat.img"
        with fat.open("xb") as f:
            f.truncate(SECTORS * 512)
        label = "KUI-DESKTOP" if desktop else "KUI-LOG"
        subprocess.run(["mkfs.fat", "-F", "32", "-s", "1", "-n", label,
                        "-h", str(START), fat], check=True)
        source = (root / "boot/limine/limine.conf").read_text()
        entry = source[source.index("/kui (8260 probe)"):].split("\n/", 1)[0].strip()
        if entry.count("cmdline: intel-wifi=probe") != 1:
            raise ValueError("missing 8260 boot arguments")
        if desktop:
            choices = [("desktop", DESKTOP_FLAGS)]
        else:
            # Allocate KUIBOOT.LOG first, immediately after the root cluster.
            log = tmp / "KUIBOOT.LOG"
            log.write_bytes(bytes(LOG_BYTES))
            subprocess.run(["mcopy", "-i", fat, log, "::/"], check=True)
            choices = [("probe", "intel-wifi=probe wifi-log=usb"),
                       ("wpa2", "intel-wifi=probe wifi-log=usb wifi-wpa2=prompt")]
        entries = [entry.replace("(8260 probe)", f"(8260 {name})").replace(
            "intel-wifi=probe", flags) for name, flags in choices]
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
        if desktop:
            # A DOS partition table stays valid when flashed to a larger stick.
            # Never import a host's existing home or its Gateway credentials.
            home = tmp / "home.img"
            runpy.run_path("scripts/make-home.py")["prepare"](home, HOME_SECTORS * 512)
            if home.stat().st_size != HOME_SECTORS * 512:
                raise ValueError("wrong desktop home size")
            sectors = HOME_START + HOME_SECTORS
            table = (f"label: dos\nstart={START}, size={SECTORS}, type=ef\n"
                     f"start={HOME_START}, size={HOME_SECTORS}, type=da\n")
        else:
            verify_log(fat)
            sectors = SECTORS + 2 * START
            table = f"label: gpt\nstart={START}, size={SECTORS}, type=U\n"
        with image.open("xb") as f:
            f.truncate(sectors * 512)
        subprocess.run(["sfdisk", "--quiet", image], input=table.encode(), check=True)
        with image.open("r+b") as f:
            f.seek(START * 512)
            with fat.open("rb") as src:
                shutil.copyfileobj(src, f)
            if desktop:
                f.seek(HOME_START * 512)
                with home.open("rb") as src:
                    shutil.copyfileobj(src, f)
        with image.open("rb") as src, output.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        print(f"{output} created. Boot partition starts at LBA {START}.")
        if desktop:
            print(f"Blank tagged /home at LBA {HOME_START}, {HOME_SECTORS} sectors.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--desktop", action="store_true")
    args = parser.parse_args()
    create(Path("build/wifi-root"), args.output, timeout="5" if args.desktop else "no", desktop=args.desktop)
