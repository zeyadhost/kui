#!/usr/bin/env python3
"""Package build/kui-xenon.elf into ready-to-run Xbox 360 XeLL boot media.

Outputs under build/xenon-dist/:
  - xenon.elf, kboot.conf, se98.bin, artwork.zip for the first FAT32 USB volume.
  - kui-xenon.iso      Rock Ridge / Joliet ISO with /xenon.elf (burn to DVD or mount as ODD).
  - kui-xenon-usb.img  Raw 192 MiB disk image with boot and data FAT32 partitions.
                       Write directly to a USB stick (balenaEtcher / Rufus / dd) and boot XeLL.
"""

import argparse
import hashlib
import shutil
import struct
import subprocess
from pathlib import Path

from xenon_data import add_data_partition
from xenon_media import boot_files, make_dvd

ROOT = Path(__file__).resolve().parent.parent

PART_START_LBA = 2048
SECTOR_SIZE = 512
IMAGE_SECTORS = 262144  # 128 MiB before appending the data partition
PART_SECTORS = IMAGE_SECTORS - PART_START_LBA
PART_OFFSET_BYTES = PART_START_LBA * SECTOR_SIZE


def write_mbr(img: Path) -> None:
    with img.open("r+b") as f:
        f.seek(0)
        mbr = bytearray(512)
        # Single bootable FAT32 LBA partition (type 0x0C).
        mbr[446] = 0x80
        mbr[447:450] = bytes([0xFE, 0xFF, 0xFF])
        mbr[450] = 0x0C
        mbr[451:454] = bytes([0xFE, 0xFF, 0xFF])
        struct.pack_into("<II", mbr, 454, PART_START_LBA, PART_SECTORS)
        mbr[510:512] = b"\x55\xaa"
        f.write(mbr)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, default=ROOT / "build/kui-xenon.elf")
    parser.add_argument("--out", type=Path, default=ROOT / "build/xenon-dist")
    args = parser.parse_args()

    if not args.elf.is_file():
        raise SystemExit(f"Missing kernel ELF {args.elf}; run `make xenon` first")
    for tool in ("xorriso", "mkfs.fat", "mcopy", "mdir", "mtype"):
        if not shutil.which(tool):
            raise SystemExit(f"Missing required packaging tool: {tool}")

    out = args.out
    out.mkdir(parents=True, exist_ok=True)

    usb_elf = out / "xenon.elf"
    shutil.copyfile(args.elf, usb_elf)

    # 1. DVD ISO image containing xenon.elf.
    iso = out / "kui-xenon.iso"
    iso.unlink(missing_ok=True)
    files = boot_files(usb_elf)
    make_dvd(iso, files)

    # 2. Raw FAT32 USB disk image.
    img = out / "kui-xenon-usb.img"
    with img.open("wb") as f:
        f.truncate(IMAGE_SECTORS * SECTOR_SIZE)
    write_mbr(img)
    subprocess.run(
        [
            "mkfs.fat", "-F", "32", "--offset", str(PART_START_LBA),
            "-S", str(SECTOR_SIZE), "-n", "KUI_XENON",
            # mkfs.fat takes 1 KiB blocks even with -S 512 and a sector offset.
            str(img), str(PART_SECTORS * SECTOR_SIZE // 1024),
        ],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    with img.open("rb") as source:
        source.seek(PART_OFFSET_BYTES)
        boot = source.read(SECTOR_SIZE)
    sector_bytes = struct.unpack_from("<H", boot, 11)[0]
    volume_sectors = struct.unpack_from("<I", boot, 32)[0]
    if sector_bytes != SECTOR_SIZE or volume_sectors != PART_SECTORS:
        raise SystemExit(f"FAT32 size mismatch: {volume_sectors} sectors of {sector_bytes} bytes")
    spec = f"{img}@@{PART_OFFSET_BYTES}"
    for file in files:
        subprocess.run(["mcopy", "-o", "-i", spec, file, f"::/{file.name}"], check=True)
        data = subprocess.check_output(["mtype", "-i", spec, f"::/{file.name}"])
        if data != file.read_bytes():
            raise SystemExit(f"FAT32 verification failed for {file.name}")
    listing = subprocess.check_output(["mdir", "-i", spec, "::/"], text=True)
    if "xenon" not in listing.lower():
        raise SystemExit(f"FAT32 verification failed: xenon.elf not listed in {img}\n{listing}")

    add_data_partition(img)
    readme = out / "README-XBOX360.txt"
    readme.write_text(
        f"""kui on Xbox 360 (PowerPC64 Xenon) - bootable via XeLL
====================================================

This is an interactive PowerPC64 port of the kui desktop shell (Compact + Classic chrome,
OpenUI runtime, USB keyboard/mouse, wired/wireless Xbox 360 controller input via OHCI,
Xenos tiled scanout, and Xenos square-wave sound).

Three ways to run it (all use XeLL):

1. FAT32 USB stick (easiest, recommended)
   - Format a USB stick as FAT32 (MBR partition) OR flash kui-xenon-usb.img directly.
   - Copy xenon.elf, kboot.conf, se98.bin and artwork.zip to the root when preparing by hand.
     If XeLL calls the volume something other than uda0, edit both paths in kboot.conf.
   - Write kui-xenon-usb.img to a USB stick with balenaEtcher, Rufus (DD mode), or:
       sudo dd if=kui-xenon-usb.img of=/dev/sdX bs=4M conv=fsync status=progress
     (Replace /dev/sdX with the USB stick device; this erases the USB stick.)
   - Plug the USB stick into the Xbox 360 and boot XeLL (XeLL-Reloaded).
   - XeLL loads the separate SE98 icon module via kboot.conf before it starts kui.

2. Burned DVD
   - Burn kui-xenon.iso to a DVD-R (image mode, not a data file dragged onto a disc).
   - Insert it and boot XeLL; XeLL loads the same files as USB.

3. Network / TFTP (if XeLL is configured for TFTP)
   - Rename xenon.elf if needed or select it from the XeLL boot menu.

Artwork sources and notices are in artwork.zip. SE98 icons are licensed under GPL-2.0.

Terminal storage
  - The 192 MiB USB image includes a separate 64 MiB KUI_DATA partition.
    Use a spare stick. Flashing the image erases existing data, including KUI_DATA.
    Boot files and manually formatted USB volumes stay read-only.
  - Type use data, then try create empty.txt, write note.txt Hello, cat note.txt,
    rename note.txt saved.txt, ls, rm empty.txt. Type use boot to return.
  - Quote names with spaces. Replacing or deleting requires confirm as the very
    next command. Type cancel to abandon it. Deletion is permanent.
  - Root files only. Use printable ASCII names up to 80 characters. The file
    limit is 64 KiB. Terminal writes one line, up to 200 characters per command.
  - The modification date 1980-01-01 means unknown.
  - Keep the stick connected. After interruption, restart and run use data
    before accessing the stick on another OS. Stop if recovery reports damage.
    Keep backups. Hardware write caching and torn sectors can cause data loss.

Controls
  - USB keyboard and USB mouse: plug in and use (left button clicks, keyboard types).
  - Wired Xbox 360 controller (USB):
      Left stick   Move mouse cursor
      A            Left click
      X            Right click (or open Start menu on desktop)
      B / Back     Esc (close menus / unfocus)
      Y            Open Run dialog
      D-pad        Arrow keys (menu navigation)
      Start        Open / close Start menu
  - System -> Hardware tab lists controls on screen.

Boot options (in FDT /chosen/bootargs if launched from kboot.conf):
  - chrome=classic   Start in Classic Windows-style chrome instead of default Compact.

Checksums (SHA-256):
"""
    )
    for path in (*files, iso, img):
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        with readme.open("a") as fh:
            fh.write(f"  {digest}  {path.name}\n")

    print(listing)
    print(f"Packaged Xbox 360 media in {out}:")
    for path in (*files, iso, img, readme):
        print(f"  {path.name}: {path.stat().st_size:,} bytes")


if __name__ == "__main__":
    main()
