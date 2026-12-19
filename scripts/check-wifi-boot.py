"""Boot plain, probe and desktop Wi-Fi entries from the lab build against a disposable tagged home."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]


def image_for(temp, mode):
    # Only the disposable test image receives alternate command lines.
    root = temp / "root"
    config = root / "boot/limine/limine.conf"
    original = Path("build/wifi-root/boot/limine/limine.conf").read_text()
    entries = [line for line in original.splitlines() if line.startswith("/")]
    entry = 1 if mode == "plain" else entries.index("/kui (8260 probe)") + 1
    if mode in ("desktop", "conflict", "panel"):
        flags = "intel-wifi=desktop wifi-wpa2=prompt"
        if mode == "panel":
            flags = "intel-wifi=desktop wifi-wpa2=panel"
        if mode == "conflict":
            flags += " intel-wifi=probe"
        original = original.replace("cmdline: intel-wifi=probe", "cmdline: " + flags, 1)
    if mode == "mixed-services":
        flags = "intel-wifi=probe wifi-wpa2=prompt wifi-gateway=pair wifi-monid=prompt"
        original = original.replace("cmdline: intel-wifi=probe", "cmdline: " + flags, 1)
    config.write_text(f"timeout: 0\ndefault_entry: {entry}\n" + original.split("\n", 1)[1])
    iso = temp / f"{mode}.iso"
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
    plain_iso = image_for(temp, "plain")
    with boot(temp, "plain", devices=virtio, captures=temp, boot_iso=plain_iso):
        plain = (temp / "plain.log").read_text()
        assert "[home] persistent" in plain and "wifi:" not in plain, plain

    desktop = image_for(temp, "desktop")
    with boot(temp, "desktop", devices=virtio, captures=temp, boot_iso=desktop):
        log = (temp / "desktop.log").read_text()
        assert "wifi: desktop mode. Tagged /home mounted" in log, log
        assert log.index("[home] persistent") < log.index("wifi: 8086:24f3 absent, skipped"), log
        assert "[net] Intel 8260 offline" in log, log
    print("Desktop mode found persistent home and reported the absent 8260.")
    with boot(temp, "nohome", captures=temp, boot_iso=desktop):
        log = (temp / "nohome.log").read_text()
        assert "desktop mode requires a mounted tagged /home" in log, log
        assert "[net] Intel 8260 offline" in log and "8086:24f3" not in log, log
    print("Desktop mode refused the radio before probing without tagged home.")
    gpt = runpy.run_path("scripts/check-nvme-home.py")
    nvme = gpt["fixture"](temp)
    panel = image_for(temp, "panel")
    with boot(temp, "panel", devices=gpt["nvme"](nvme), captures=temp, boot_iso=panel):
        log = (temp / "panel.log").read_text()
        assert "[block] home=nvme-partition sectors=32768" in log
        assert "[home] persistent" in log and "Tagged /home mounted. Choose Wi-Fi in Start." in log
        assert "[net] Intel 8260 offline. Connect from the Wi-Fi window." in log
    print("Desktop panel boot mounted the tagged NVMe partition without a USB device.")
    before = disk.read_bytes()
    conflict = image_for(temp, "conflict")
    with boot(temp, "conflict", devices=virtio, captures=temp, boot_iso=conflict):
        log = (temp / "conflict.log").read_text()
        assert "conflicting modes" in log and "[home] RAM only" in log, log
        assert "[block] home=" not in log and "8086:24f3" not in log, log
    assert disk.read_bytes() == before
    print("Mixed flags kept storage offline and skipped the radio.")
    mixed = image_for(temp, "mixed-services")
    with boot(temp, "mixed", devices=virtio, captures=temp, boot_iso=mixed):
        log = (temp / "mixed.log").read_text()
        assert "without Monid, log export or HEAD mode" in log, log
        assert "8086:24f3" not in log and "Monid: pending" not in log, log
        assert "[home] RAM only" in log and disk.read_bytes() == before
    print("Gateway and Monid together were rejected before radio discovery.")
    lab = image_for(temp, "probe")
    with boot(temp, "lab", devices=virtio, captures=temp, boot_iso=lab):
        log = (temp / "lab.log").read_text()
        assert "wifi: probe mode" in log and "[home] RAM only" in log, log
        assert log.index("wifi: 8086:24f3 absent, skipped") < log.index("[home] RAM only"), log
        assert "[block] home=" not in log, log
        assert "lab-log:" not in log, log

    before_nvme = nvme.read_bytes()
    with boot(temp, "nvme-lab", devices=gpt["nvme"](nvme), captures=temp, boot_iso=lab):
        log = (temp / "nvme-lab.log").read_text()
        assert "[home] RAM only" in log and "[block] home=" not in log
    assert nvme.read_bytes() == before_nvme
    print("The probe left the partitioned NVMe home offline and unchanged.")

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
    print("The probe kept virtio and USB home offline and unchanged.")
