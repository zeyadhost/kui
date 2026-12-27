"""Check graphical file controls and verify their effects from the native shell."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from compact_pixels import colour, icon

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/files-tests").resolve()
out.mkdir(exist_ok=True)

# Locate the unscaled client by the list bevel. All samples below avoid
# the cursor and glyphs and use the same local coordinates as Files.
def capture(name):
    return subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-depth", "8", "rgb:-"])


def sample(frame, x, y):
    i = ((top+y)*1280 + left+x)*3
    return int.from_bytes(frame[i:i+3], "big")


def pixel(frame, x, y, role):
    actual = sample(frame, x, y)
    assert actual == colour(role), (x, y, hex(actual), role)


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
        bevel = colour("shadow").to_bytes(3, "big")*487 + colour("highlight").to_bytes(3, "big")
        divider = empty.find(colour("face").to_bytes(3, "big") + bevel)
        assert divider >= 0, "Missing Compact list bevel"
        top, left = divmod(divider//3 + 1, 1280)
        top -= 50
        pixel(empty, 44, 4, "face")
        pixel(empty, -3, 4, "face")
        icon(lambda x, y: sample(empty, x, y), 86, 6, 48, colour("face"))
        icon(lambda x, y: sample(empty, x, y), 74, 31, 59, colour("field"))

        # White paper on the unavailable Copy icon is mixed halfway toward the face.
        paper = sum((((colour("face") >> shift) & 255) + 256) // 2 << shift
                    for shift in (16, 8, 0))
        assert sample(empty, 148, 9) == paper

        # Empty folders disable Copy. Dragging New dir to Sort must trigger neither.
        move(150, 18)
        button(True)
        pixel(capture("disabled"), 126, 4, "face")
        button(False)
        move(72, 18)
        hover = capture("hover")
        pixel(hover, 64, 0, "highlight")
        pixel(hover, 66, 4, "hover")
        pixel(hover, 123, 27, "shadow")
        pixel(hover, 124, 27, "face")
        button(True)
        held = capture("held")
        pixel(held, 64, 0, "shadow")
        pixel(held, 66, 4, "press")
        icon(lambda x, y: sample(held, x, y), 87, 7, 48, colour("press"))
        move(406, 18)
        button(False)
        pixel(capture("sort-hover"), 380, 4, "hover")
        move(458, 36)  # Clear the command hint before comparing the status text.
        cancelled = capture("cancelled")
        pixel(cancelled, 2, 29, "face")
        for y in range(250, 268):
            start = ((top+y)*1280 + left)*3
            assert cancelled[start:start+488*3] == empty[start:start+488*3]

        move(82, 18)
        button(True)
        button(False)
        pixel(capture("prompt"), 2, 29, "bright")
        keys(*"projects", "ret")
        selected = capture("selected")
        pixel(selected, 220, 72, "accent")
        keys("ret")
        snap("project")
        keys("m", *"notes", "ret")
        snap("notes")
        keys("m", *"work", "ret", "down")
        focused = capture("focused")
        pixel(focused, 221, 93, "ink")
        pixel(focused, 220, 93, "accent")
        pixel(focused, 220, 106, "ink")
        pixel(focused, 221, 106, "accent")
        move(60, 74)
        hovered = capture("row-hover")
        pixel(hovered, 220, 72, "hover")
        pixel(hovered, 220, 106, "ink")
        button(True)
        pixel(capture("row-press"), 220, 72, "checked")
        button(False)
        pointer = capture("row-selected")
        pixel(pointer, 220, 72, "accent")
        pixel(pointer, 220, 92, "field")
        icon(lambda x, y: sample(pointer, x, y), 8, 72, 45, colour("accent"))
        # A 1280×720 maximized frame could fit a doubled canvas. Helvetica
        # and the toolbar must remain native and centred in the client.
        move(869-left, 194-top)
        button(True)
        button(False)
        maximized = capture("maximized")
        assert sample(maximized, 4-left, 4-top) == colour("accent")
        icon(lambda x, y: sample(maximized, x, y), 86, 6, 48, colour("face"))
        assert sample(maximized, 0, 50) == colour("shadow")
        assert sample(maximized, 487, 50) == colour("highlight")
        keys("q")
        time.sleep(.45)
        keys(*"ls", "spc", "slash", *"home", "slash", *"projects", "ret")
        lines = rows(snap("check"), shell=True)
        assert {"notes/", "work/"} <= set(" ".join(lines).split()), lines
    print("Graphical file controls and shell-visible operations passed")
