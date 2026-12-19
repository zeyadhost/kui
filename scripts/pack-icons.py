#!/usr/bin/env python3
"""Rasterize the desktop icon sources and build the optional Limine theme module."""
from pathlib import Path
import shutil
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets/icons"
OUTPUT = ROOT / "build/icon-pack"
MAGIC = b"KUIICON1"


def main():
    names = [
        line.split("\t", 1)[0]
        for line in (ASSETS / "catalog.tsv").read_text().splitlines()
        if line and not line.startswith("#")
    ]
    rgba = bytearray(MAGIC)
    for size in (16, 32):
        folder = OUTPUT / f"{size}x{size}"
        folder.mkdir(parents=True, exist_ok=True)
        for name in names:
            source = ASSETS / "papirus" / str(size) / f"{name}.svg"
            if name == "kui-logo":
                source = ROOT / "assets/logo.svg"
            png = folder / f"{name}.png"
            css = ["--stylesheet", str(ASSETS / "tray-colors.css")] if size == 16 and name.startswith("bridge-") else []
            subprocess.run(
                ["rsvg-convert", "-w", str(size), "-h", str(size), *css, "-o", str(png), str(source)],
                check=True,
            )
            pixels = subprocess.check_output([shutil.which("magick") or "convert", str(png), "-depth", "8", "rgba:-"])
            if len(pixels) != size * size * 4 or not any(pixels[3::4]):
                raise ValueError(f"Invalid {size}px sprite for {name}")
            rgba.extend(pixels)
    (ASSETS / "kui-icons.rgba").write_bytes(rgba)
    with ZipFile(ROOT / "build/kui-icon-pack.zip", "w", ZIP_DEFLATED) as archive:
        for folder in (OUTPUT / "16x16", OUTPUT / "32x32"):
            for name in names:
                png = folder / f"{name}.png"
                archive.write(png, png.relative_to(OUTPUT))
        archive.write(ROOT / "assets/logo.svg", "assets/logo.svg")
        archive.write(ROOT / "LICENSE", "LICENSE")
        archive.write(ROOT / "Makefile", "Makefile")
        archive.write(Path(__file__), "scripts/pack-icons.py")
        archive.write(ROOT / "scripts/build-carbon.py", "scripts/build-carbon.py")
        for file in ASSETS.rglob("*"):
            if file.is_file():
                archive.write(file, Path("assets/icons") / file.relative_to(ASSETS))


if __name__ == "__main__":
    main()
