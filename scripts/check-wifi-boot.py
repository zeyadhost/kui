"""Boot both entries from the lab build against a disposable tagged home."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]


def image_for(temp, lab):
    # Keep the actual Limine entries and kernel. Only automate menu selection.
    root = temp / "root"
    config = root / "boot/limine/limine.conf"
    original = Path("build/wifi-root/boot/limine/limine.conf").read_text()
    entries = [line for line in original.splitlines() if line.startswith("/")]
    entry = entries.index("/kui (8260 probe)") + 1 if lab else 1
    config.write_text(f"timeout: 0\ndefault_entry: {entry}\n" + original.split("\n", 1)[1])
    iso = temp / ("lab.iso" if lab else "plain.iso")
    subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J",
                    "-b", "boot/limine/limine-bios-cd.bin", "-no-emul-boot",
                    "-boot-load-size", "4", "-boot-info-table", root, "-o", iso],
                   check=True, stderr=subprocess.PIPE)
    return iso


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    shutil.copytree("build/wifi-root", temp / "root")
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    prepare(disk, 4 * 1024**2)
    drive = ["-drive", f"file={disk},format=raw,if=none,id=home"]
    virtio = drive + ["-device", "virtio-blk-pci,drive=home"]
    plain_iso = image_for(temp, False)
    with boot(temp, "plain", devices=virtio, captures=temp, boot_iso=plain_iso):
        plain = (temp / "plain.log").read_text()
        assert "[home] persistent" in plain and "wifi:" not in plain, plain

    before = disk.read_bytes()
    lab = image_for(temp, True)
    with boot(temp, "lab", devices=virtio, captures=temp, boot_iso=lab):
        log = (temp / "lab.log").read_text()
        assert "[home] RAM only" in log, log
        assert log.index("wifi: 8086:24f3 absent, skipped") < log.index("[home] RAM only"), log
        assert "[block] home=" not in log, log
        assert "lab-log:" not in log, log

    # A later explicit mount can also bind a tagged USB disk.
    for label, image in [("usb-plain", plain_iso), ("usb-lab", lab)]:
        with boot(temp, label, devices=drive + ["-device", "qemu-xhci,id=xhci"],
                  captures=temp, controls=True, boot_iso=image, delay=.1) as (keys, snap, rpc):
            rpc("device_add", driver="usb-storage", id="usbhome", bus="xhci.0", drive="home")
            time.sleep(1.5)
            keys("f3")
            time.sleep(.5)
            keys(*"mount", "spc", "slash", *"home", "ret")
            time.sleep(.5)
            keys(*"mount", "ret")
            lines = rows(snap(label + "-mount"))
            if image == lab:
                assert any("Check /home disk" in line for line in lines), lines
                assert any("RAM only" in line for line in lines), lines
            else:
                assert any("persistent" in line for line in lines), lines
    assert disk.read_bytes() == before
    print("Virtio and USB home mounted only in plain kui. The lab kept home in RAM.")
