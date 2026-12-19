"""Compare clock settings and verify Network Watch timestamps in QEMU."""
import re
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/clock").resolve()
out.mkdir(exist_ok=True)


def clock_rows(path):
    # Compare YYYY-MM-DD HH:MM at 1280x720. Seconds advance during input.
    pixels = subprocess.check_output([shutil.which("magick") or "convert", path,
                                      "-depth", "8", "gray:-"])
    def row(y):
        ink = b"".join(pixels[j*1280+246:j*1280+361] for j in range(y, y+14))
        assert min(ink) < 100, "Clock page did not render"
        return ink
    return tuple(row(y) for y in (118, 137, 156))


def check_watch(temp, image):
    # Exercise the persisted timestamp, not just the displayed Clock fields.
    devices = ("-rtc", "base=2026-12-13T14:07:00,clock=vm", "-netdev", "user,id=nic",
               "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")

    def wait_for(marker):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if marker in (out/"watch.log").read_bytes():
                return
            time.sleep(.1)
        raise AssertionError(marker)

    with boot(temp, "watch", captures=out, devices=devices, demo=True,
              controls=True, boot_iso=image, delay=.11) as (keys, _snap, rpc):
        keys("meta_l", "ret")
        time.sleep(.4)
        keys("slash", *"network", "spc", *"watch", "ret")
        wait_for(b"[APP] Previewing Network Watch")
        keys("ret")
        wait_for(b"[APP] Installed network-watch")
        time.sleep(1.5)  # Establish the initial up state before the link change.
        rpc("set_link", name="nic", up=False)
        wait_for(b"[WATCH] Link down")
    stamps = re.findall(rb"2026-12-13 (\d\d):\d\d:\d\d", (temp/"state").read_bytes())
    assert stamps and set(stamps) == {b"14"}, stamps
    print("Network Watch journal used the 14:07 RTC with a +02:00 desktop offset")


def check(label, args, raw, local):
    config.write_text(original.replace("    protocol: limine",
                      "    protocol: limine\n    cmdline: "+args, 1) if args else original)
    image = temp/(label+".iso")
    subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J", "-b",
                    "boot/limine/limine-bios-cd.bin", "-no-emul-boot", "-boot-load-size",
                    "4", "-boot-info-table", root, "-o", image], check=True, stderr=subprocess.PIPE)
    with boot(temp, label, captures=out, boot_iso=image,
              devices=("-rtc", f"base=2026-12-13T{raw}:00,clock=vm")) as (keys, snap):
        line = next(s for s in (out/(label+".log")).read_text().splitlines()
                    if s.startswith("clock:"))
        print(line)
        assert re.findall(r"2026-12-13 (\d\d:\d\d):\d\d", line) == [raw, "14:07", local]
        keys("tab", "left")
        rows = clock_rows(snap(label))
        if not args:
            assert rows[0] == rows[1] == rows[2]
            # Two +1 hour clicks with no boot arguments.
            keys("tab", "tab", "tab", "tab", "ret", "ret")
            rows = clock_rows(snap("manual"))
            assert rows[0] == rows[2] != rows[1]
            keys("tab", "ret")  # Interpret the same RTC as local time.
            raw_row, desktop, utc = clock_rows(snap("manual-local"))
            assert raw_row == desktop == rows[0] and utc != raw_row
        return rows


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        root = temp/"iso_root"
        shutil.copytree("build/iso_root", root)
        config = root/"boot/limine/limine.conf"
        original = config.read_text()
        manual = check("utc", "", "14:07", "14:07")
        assert check("east", "utc-offset=+2", "14:07", "16:07") == manual
        check_watch(temp, temp/"east.iso")
        west = check("west", "rtc=local utc-offset=-03:30", "10:37", "10:37")
        assert west[0] == west[1] != west[2] == manual[2]
        print("UTC 14:07, Cairo 16:07 and UTC-03:30 10:37 agree in System and on serial")
