"""Verify read-only FAT32 imports on VirtIO alongside a writable home volume."""
import hashlib
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/fat-tests").resolve()
out.mkdir(exist_ok=True)


def digest(disk):
    with disk.open("rb") as f:
        return hashlib.file_digest(f, "sha256").digest()


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "fat"
    with disk.open("wb") as f:
        f.truncate(64 * 1024 ** 2)
    subprocess.run(["mkfs.fat", "-F", "32", "-n", "KUIIMPORT", disk], check=True)
    source = temp / "docs"
    source.mkdir()
    (source / "readme").write_text("kui\n" * 512 + "import complete\n")
    subprocess.run(["mcopy", "-i", disk, "-s", source, "::/"], check=True)
    before = digest(disk)
    home = temp / "home"
    subprocess.run([sys.executable, "scripts/make-home.py", str(home)], check=True)
    devices = ("-drive", f"file={home},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home",
               "-drive", f"file={disk},format=raw,if=none,id=fat,readonly=on",
               "-device", "virtio-blk-pci,drive=fat,disable-legacy=on")
    with boot(temp, "import", devices=devices, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.4)
        for cmd in ["cp /media/docs/readme /home/note", "tail /home/note", "rm -f /media/docs/readme"]:
            keys(*({" ": "spc", "/": "slash","-":"minus"}.get(c,c) for c in cmd), "ret")
            time.sleep(.35)
        text = rows(snap("import"))
        print(text)
        assert "import complete" in text and any("exit 1" in line for line in text)
    assert before == digest(disk)
    print("FAT32 copy and read-only checks passed")
