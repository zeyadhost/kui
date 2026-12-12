"""Exercise FAT32 volume discovery, long names, bounds and read-only imports."""
import hashlib
from pathlib import Path
import runpy
import shutil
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


def partition(volume, layout):
    disk = volume.with_name(layout)
    with disk.open("wb") as f:
        f.truncate(68 * 1024 ** 2)
    kind = "c" if layout == "dos" else "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"
    subprocess.run(["sfdisk", "--quiet", disk], check=True, text=True,
                   input=f"label: {layout}\nstart=2048, size=131072, type={kind}\n")
    with volume.open("rb") as src, disk.open("r+b") as dst:
        dst.seek(2048 * 512)
        shutil.copyfileobj(src, dst)
    return disk


def verify(disk, accepted=True):
    before = digest(disk)
    label = disk.name if accepted else "corrupt-" + disk.name
    devices = ("-drive", f"file={home},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home",
               "-drive", f"file={disk},format=raw,if=none,id=fat,readonly=on",
               "-device", "virtio-blk-pci,drive=fat,disable-legacy=on")
    with boot(temp, label, devices=devices, delay=.085, captures=out) as (keys, snap):
        log = (out / (label + ".log")).read_text()
        assert ("[fat32] /media entries=3" in log) == accepted, log
        if accepted:
            keys("f3")
            time.sleep(.4)
            commands = ["cat /media/docs/longfilenameexample"]
            if label == "volume":
                commands += ["cp /media/docs/readme /home/note", "tail /home/note",
                             "rm -f /media/docs/readme"]
            for cmd in commands:
                keys(*({" ": "spc", "/": "slash", "-": "minus"}.get(c, c) for c in cmd), "ret")
                time.sleep(.35)
            text = rows(snap(label))
            print(text)
            assert "long name ok" in text, text
            if label == "volume":
                assert "import complete" in text and any("exit 1" in line for line in text), text
        else:
            assert "[fat32]" not in log, log
    assert before == digest(disk)
    print(label, "passed", flush=True)


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    volume = temp / "volume"
    with volume.open("wb") as f:
        f.truncate(64 * 1024 ** 2)
    subprocess.run(["mkfs.fat", "-F", "32", "-n", "KUIIMPORT", volume], check=True)
    source = temp / "docs"
    source.mkdir()
    (source / "readme").write_text("kui\n" * 150000 + "import complete\n")
    (source / "longfilenameexample").write_text("long name ok\n")
    subprocess.run(["mcopy", "-i", volume, "-s", source, "::/"], check=True)
    home = temp / "home"
    subprocess.run([sys.executable, "scripts/make-home.py", str(home)], check=True)
    verify(volume)
    for layout in ("dos", "gpt"):
        disk = partition(volume, layout)
        verify(disk)
        with disk.open("r+b") as f:
            if layout == "dos":
                f.seek(446 + 12)
                f.write((8192).to_bytes(4, "little"))  # BPB exceeds partition
            else:
                f.seek(2 * 512 + 56)
                f.write(b"X")  # entry array no longer matches header CRC
        verify(disk, accepted=False)
    print("FAT32 whole volume, MBR, GPT, long names and read-only checks passed")
