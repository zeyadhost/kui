"""Build the same independent XeLL boot files for USB, DVD and the emulator."""
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def kboot(mount, *, user_test=False):
    # XeLL 0.993 tries TFTP for unqualified names, even from a local disc.
    args = " usertest" if user_test else ""
    return f'#KBOOTCONFIG\ntimeout=0\nkui="{mount}:/xenon.elf initrd={mount}:/se98.bin{args}"\n'


def boot_files(elf):
    directory = elf.parent
    config = directory / "kboot.conf"
    pack = directory / "se98.bin"
    sources = directory / "artwork.zip"
    config.write_text(kboot("uda0"))
    subprocess.run([sys.executable, ROOT / "scripts/pack-se98.py", pack], check=True)
    with zipfile.ZipFile(sources, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for folder in ("assets/icons", "assets/fonts"):
            for path in sorted((ROOT / folder).rglob("*")):
                if path.is_file():
                    archive.write(path, path.relative_to(ROOT))
        for file in ("scripts/pack-se98.py", "scripts/pack-icons.py", "assets/logo.svg", "assets/terminal-LICENSES", "LICENSE"):
            archive.write(ROOT / file, file)
    return (elf, config, pack, sources)


def make_dvd(iso, files, *, user_test=False):
    with tempfile.TemporaryDirectory() as temp:
        config = Path(temp) / "kboot.conf"
        config.write_text(kboot("dvd0", user_test=user_test))
        grafts = [f"{file.name}={config if file.name == config.name else file}" for file in files]
        subprocess.run([
            "xorriso", "-as", "mkisofs", "-quiet", "-R", "-J", "-V", "KUI_XENON",
            "-o", iso, "-graft-points", *grafts,
        ], check=True)
