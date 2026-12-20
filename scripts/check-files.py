"""Check graphical file controls and verify their effects from the native shell."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/files-tests").resolve()
out.mkdir(exist_ok=True)

# Locate the unscaled client by its path divider. All samples below avoid
# the cursor and glyphs and use the same local coordinates as Files.
def capture(name):
    return subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-depth", "8", "rgb:-"])


def pixel(frame, x, y, expected):
    i = ((top+y)*1280 + left+x)*3
    actual = frame[i:i+3].hex()
    assert actual == expected, (x, y, actual, expected)


def move(x, y):
    rpc("input-send-event", events=[
        {"type": "abs", "data": {"axis": "x", "value": (left+x)*32767//1279}},
        {"type": "abs", "data": {"axis": "y", "value": (top+y)*32767//719}}])
    time.sleep(.2)


def button(down):
    rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
    time.sleep(.2)


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "desktop", captures=out, delay=.14, controls=True,
              devices=("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")) as (keys, snap, rpc):
        keys("f3")
        time.sleep(.5)
        keys(*"files", "spc", "minus", "g", "ret")
        time.sleep(.65)
        empty = capture("empty")
        divider = empty.find(bytes.fromhex("bacdcc")*488)
        assert divider >= 0, "Missing Compact path divider"
        top, left = divmod(divider//3, 1280)
        top -= 63
        pixel(empty, 44, 4, "dfe9e8")
        pixel(empty, -4, 4, "edf3f2")

        # Empty folders disable Copy. Dragging New dir to Sort must trigger neither.
        move(150, 18)
        button(True)
        pixel(capture("disabled"), 124, 4, "dfe9e8")
        button(False)
        move(82, 18)
        hover = capture("hover")
        pixel(hover, 44, 4, "d5eee8")
        pixel(hover, 119, 31, "d5eee8")
        pixel(hover, 120, 31, "dfe9e8")
        button(True)
        pixel(capture("held"), 44, 4, "9bd6ca")
        move(406, 18)
        button(False)
        cancelled = capture("cancelled")
        pixel(cancelled, 380, 4, "d5eee8")
        for y in range(244, 268):
            start = ((top+y)*1280 + left)*3
            assert cancelled[start:start+488*3] == empty[start:start+488*3]

        move(82, 18)
        button(True)
        button(False)
        pixel(capture("prompt"), 2, 244, "006c65")
        keys(*"projects", "ret")
        pixel(capture("selected"), 220, 72, "b9e4db")
        keys("ret")
        snap("project")
        keys("m", *"notes", "ret")
        snap("notes")
        keys("m", *"work", "ret", "down")
        focused = capture("focused")
        for y in (84, 85, 102, 103):
            pixel(focused, 220, y, "006c65")
        pixel(focused, 220, 86, "b9e4db")
        move(60, 74)
        pixel(capture("row-hover"), 220, 72, "d5eee8")
        button(True)
        pixel(capture("row-press"), 220, 72, "9bd6ca")
        button(False)
        pointer = capture("row-selected")
        pixel(pointer, 220, 64, "b9e4db")
        pixel(pointer, 220, 84, "ffffff")
        keys("q")
        time.sleep(.45)
        keys(*"ls", "spc", "slash", *"home", "slash", *"projects", "ret")
        lines = rows(snap("check"))
        assert {"notes/", "work/"} <= set(" ".join(lines).split()), lines
    print("Graphical file controls and shell-visible operations passed")
