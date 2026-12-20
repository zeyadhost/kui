#!/usr/bin/env python3
"""Run after make wifi-probe. Exercise real scanout and keyboard input in KVM."""
import re
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

lab = runpy.run_path("scripts/check-lab-log.py")
out = Path("build/boot-console")
out.mkdir(exist_ok=True)
last = "lab-log: continuing to desktop in 5 seconds. Press F1 there to review the boot log."
fixture = """
for n in 1..=560 {
    output(&format!("wifi: console test row {n:04}"), None);
}
output("wifi: console test scan complete", Some("private-canary"));
output("", Some("hint-canary"));
"""

# Compare the exact 8x16 glyph masks in the last live row, independently
# of serial. A serial success alone cannot prove the framebuffer scrolled.
font = Path("kernel/src/gfx/font.rs").read_text().split("const FONT_8X16:")[1].split("];\n")[0]
glyphs = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-fA-F]{2})", font))
assert len(glyphs) == 95*16


def check_row(image, text, y=696):
    xsize = len(text)*8
    data = subprocess.check_output([shutil.which("magick") or "convert", image, "-crop",
                                    f"{xsize}x16+8+{y}", "+repage", "-depth", "8", "gray:-"])
    expected = bytes(bool(glyphs[(ord(c)-32)*16+y] & (128 >> bit))
                     for y in range(16) for c in text for bit in range(8))
    assert bytes(v > 80 for v in data) == expected, (image, text)


def capture(monitor, name, key=None):
    if key:
        monitor.write(f"sendkey {key}\n".encode())
        monitor.flush()
        time.sleep(.4)
    raw = out / (name + ".ppm")
    raw.unlink(missing_ok=True)
    monitor.write(f"screendump {raw}\n".encode())
    monitor.flush()
    for _ in range(100):
        if raw.exists() and raw.stat().st_size >= 1280*720*3:
            break
        time.sleep(.02)
    image = raw.with_suffix(".png")
    subprocess.run([shutil.which("magick") or "convert", raw, image], check=True)
    raw.unlink()
    return image


def has_row(image, text):
    width = len(text)*8
    raw = subprocess.check_output([shutil.which("magick") or "convert", image, "-crop",
                                   f"{width}x704+8+8", "+repage", "-depth", "8", "gray:-"])
    expected = bytes(bool(glyphs[(ord(c)-32)*16+y] & (128 >> bit))
                     for y in range(16) for c in text for bit in range(8))
    pixels = bytes(v > 80 for v in raw)
    return any(pixels[i:i+len(expected)] == expected for i in range(0, len(raw), len(expected)))


def private_view(monitor, trace):
    if b"[wm] userspace compositor pid=" in trace:
        time.sleep(.7)
        latest = capture(monitor, "local", "f1")
        assert has_row(latest, "wifi: console test scan complete private-canary")
        assert has_row(latest, "wifi: requested name hint-canary")


def observe(monitor, trace):
    if not observe.live and last.encode() in trace:
        time.sleep(.15)
        check_row(capture(monitor, "live"), last)
        observe.live = True
    if b"[wm] userspace compositor pid=" in trace:
        time.sleep(.7)
        latest = capture(monitor, "latest", "f1")
        check_row(latest, last)
        for screen in (latest, out / "live.png"):
            assert has_row(screen, "wifi: console test scan complete")
            assert not has_row(screen, "wifi: console test scan complete private-canary")
            assert not has_row(screen, "wifi: requested name hint-canary")
        check_row(capture(monitor, "older-arrow", "up"), "wifi: console test row 0531")
        check_row(capture(monitor, "newer-arrow", "down"), last)
        previous = capture(monitor, "previous", "pgup")
        # The first live row immediately precedes the 43-row viewer tail.
        check_row(out / "live.png", "wifi: console test row 0531", y=8)
        check_row(previous, "wifi: console test row 0531")
        check_row(capture(monitor, "back", "pgdn"), last)
        first = capture(monitor, "first", "home")
        check_row(first, "wifi: console test row 0105")
        check_row(capture(monitor, "end", "end"), last)
        desktop = capture(monitor, "desktop", "esc")
        assert desktop.read_bytes() != latest.read_bytes()


observe.live = False
if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        home = temp / "home"
        lab["prepare"](home, 4*1024**2)
        esp = temp / "internal.img"
        root = lab["synthetic"](temp, fixture)
        lab["builder"]["create"](root, esp, timeout=0, default_entry=2)
        log = lab["boot"](temp, None, home, internal=esp, observe=observe)
        assert observe.live and log.count("wifi: console test row ") == 560
        print("Live console and 512-row desktop history verified in", out)

        assert "private-canary" not in log and "hint-canary" not in log
        config = root / "boot/limine/limine.conf"
        config.write_text(config.read_text().replace("intel-wifi=probe", "intel-wifi=probe wifi-ssid=show"))
        stick = temp / "show.img"
        lab["builder"]["create"](root, stick, timeout=0, default_entry=2)
        log = lab["boot"](temp, stick, home, observe=private_view)
        assert "KUIBOOT.LOG appended" in log
        data = subprocess.check_output(["mtype", "-i", f"{stick}@@{lab['OFFSET']}", "::/KUIBOOT.LOG"])
        for stream in (log.encode(), data):
            assert b"wifi: console test scan complete" in stream
            assert b"private-canary" not in stream and b"hint-canary" not in stream
        print("Local scan details opt-in verified, serial and USB clean")
