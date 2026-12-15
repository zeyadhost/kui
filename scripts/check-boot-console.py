#!/usr/bin/env python3
"""Run after make wifi-probe. Exercise real scanout and keyboard input in KVM."""
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import time

lab = runpy.run_path("scripts/check-lab-log.py")
out = Path("build/boot-console")
out.mkdir(exist_ok=True)
last = "lab-log: continuing to desktop in 5 seconds. Press F1 there to review the boot log."
fixture = """
for n in 1..=560 {
    output(&format!("wifi: console test row {n:04}"), None);
}
output("wifi: console test scan complete", None);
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


def observe(monitor, trace):
    if not observe.live and last.encode() in trace:
        time.sleep(.15)
        check_row(capture(monitor, "live"), last)
        observe.live = True
    if b"[wm] userspace compositor pid=" in trace:
        time.sleep(.7)
        latest = capture(monitor, "latest", "f1")
        check_row(latest, last)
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
with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    home = temp / "home"
    lab["prepare"](home, 4*1024**2)
    esp = temp / "internal.img"
    lab["builder"]["create"](lab["synthetic"](temp, fixture), esp, timeout=0, default_entry=2)
    log = lab["boot"](temp, None, home, internal=esp, observe=observe)
    assert observe.live and log.count("wifi: console test row ") == 560
    print("Live console and 512-row desktop history verified in", out)
