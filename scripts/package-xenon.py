#!/usr/bin/env python3
"""Package build/kui-xenon.elf into ready-to-run Xbox 360 XeLL boot media.

Outputs under build/xenon-dist/:
  - xenon.elf          Copy to the root of a FAT32 USB stick (XeLL auto-boots xenon.elf).
  - kui-xenon.iso      Rock Ridge / Joliet ISO with /xenon.elf (burn to DVD or mount as ODD).
  - kui-xenon-usb.img  Raw 128 MiB disk image: MBR + FAT32 partition holding xenon.elf.
                       Write directly to a USB stick (balenaEtcher / Rufus / dd) and boot XeLL.
"""

import argparse
import hashlib
import shutil
import struct
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

PART_START_LBA = 2048
SECTOR_SIZE = 512
IMAGE_SECTORS = 262144  # 128 MiB raw image (large enough for unambiguous FAT32 cluster count)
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
    for tool in ("xorriso", "mkfs.fat", "mcopy", "mdir"):
        if not shutil.which(tool):
            raise SystemExit(f"Missing required packaging tool: {tool}")

    out = args.out
    out.mkdir(parents=True, exist_ok=True)

    usb_elf = out / "xenon.elf"
    shutil.copyfile(args.elf, usb_elf)

    # 1. DVD ISO image containing xenon.elf.
    iso = out / "kui-xenon.iso"
    iso.unlink(missing_ok=True)
    subprocess.run(
        [
            "xorriso", "-as", "mkisofs", "-quiet", "-R", "-J",
            "-V", "KUI_XENON", "-o", str(iso),
            "-graft-points", f"xenon.elf={usb_elf}",
        ],
        check=True,
    )

    # 2. Raw FAT32 USB disk image.
    img = out / "kui-xenon-usb.img"
    with img.open("wb") as f:
        f.truncate(IMAGE_SECTORS * SECTOR_SIZE)
    write_mbr(img)
    subprocess.run(
        [
            "mkfs.fat", "-F", "32", "--offset", str(PART_START_LBA),
            "-S", str(SECTOR_SIZE), "-n", "KUI_XENON",
            str(img), str(PART_SECTORS),
        ],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    spec = f"{img}@@{PART_OFFSET_BYTES}"
    subprocess.run(["mcopy", "-o", "-i", spec, str(usb_elf), "::/xenon.elf"], check=True)
    listing = subprocess.check_output(["mdir", "-i", spec, "::/"], text=True)
    if "xenon" not in listing.lower():
        raise SystemExit(f"FAT32 verification failed: xenon.elf not listed in {img}\n{listing}")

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
   - If formatting yourself: copy xenon.elf to the root of the USB stick.
     (Do not put a kboot.conf or xell.conf on the same stick unless you want XeLL to run it instead.)
   - Write kui-xenon-usb.img to a USB stick with balenaEtcher, Rufus (DD mode), or:
       sudo dd if=kui-xenon-usb.img of=/dev/sdX bs=4M conv=fsync status=progress
     (Replace /dev/sdX with the USB stick device; this erases the USB stick.)
   - Plug the USB stick into the Xbox 360 and boot XeLL (XeLL-Reloaded).
   - XeLL's file loop finds usb...:/xenon.elf and boots kui automatically.

2. Burned DVD
   - Burn kui-xenon.iso to a DVD-R (image mode, not a data file dragged onto a disc).
   - Insert it and boot XeLL; XeLL finds dvd0:/xenon.elf and boots kui automatically.

3. Network / TFTP (if XeLL is configured for TFTP)
   - Rename xenon.elf if needed or select it from the XeLL boot menu.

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
    for path in (usb_elf, iso, img):
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        with readme.open("a") as fh:
            fh.write(f"  {digest}  {path.name}\n")

    print(listing)
    print(f"Packaged Xbox 360 media in {out}:")
    for path in (usb_elf, iso, img, readme):
        print(f"  {path.name}: {path.stat().st_size:,} bytes")


if __name__ == "__main__":
    main()
