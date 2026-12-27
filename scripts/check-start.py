"""Run make iso && python3 scripts/check-start.py. Inspect captures in build/start."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from compact_pixels import colour, icon

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/start").resolve()
out.mkdir(exist_ok=True)
devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
focus, selected, press = map(colour, ("ink", "accent", "press"))
face, light, edge = map(colour, ("face", "light", "edge"))
width, height = 1280, 720
bottom = height - 30
root = bottom - (11 * 23 + 3 * 8 + 6)
power = bottom - (4 * 23 + 8 + 6)


def capture(name):
    data = subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-depth", "8", "rgb:-"])
    assert len(data) == width * height * 3

    def pixel(x, y):
        i = (y * width + x) * 3
        return int.from_bytes(data[i:i+3], "big")

    return pixel


def menu(pixel, top):
    # Both rings of the flush 206 px container, including corner ownership.
    for n, (tl, br) in enumerate([(light, edge), (colour("highlight"), colour("shadow"))]):
        left, right = 4+n, 209-n
        first, last = top+n, bottom-1-n
        assert all(pixel(x, first) == tl for x in range(left, right))
        assert all(pixel(x, last) == br for x in range(left, right+1))
        assert all(pixel(left, y) == tl and pixel(right, y) == br for y in range(first, last))
    assert pixel(210, top) != light and pixel(4, top - 1) != light


def move(x, y):
    rpc("input-send-event", events=[
        {"type": "abs", "data": {"axis": "x", "value": round(x * 32767 / (width - 1))}},
        {"type": "abs", "data": {"axis": "y", "value": round(y * 32767 / (height - 1))}}])
    time.sleep(.2)


def button(down):
    rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
    time.sleep(.2)


def click(x, y):
    move(x, y)
    button(True)
    button(False)


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "start", captures=out, devices=devices, controls=True) as (keys, snap, rpc):
        initial = capture("00-desktop")
        for i, slot in enumerate((0, 1, 2, 3, 5, 4)):
            top = 12 + 65*i
            icon(initial, 36, top, slot, colour("desktop"), 32)
            label = [(y, initial(x, y)) for y in range(top+32, top+65) for x in range(4, 100)]
            assert min(y for y, c in label if c == focus) == top+39
            assert all(c in (focus, colour("desktop")) for _, c in label)
        assert all(initial(x, bottom) == light for x in range(width))
        assert all(initial(x, bottom+1) == colour("highlight") for x in range(width))
        assert all(initial(x, bottom+4) == colour("shadow") for x in range(1112, 1275))
        assert initial(122, 26) == selected and initial(122, 418) == colour("inactive_title")
        assert initial(117, 406) == colour("desktop")
        assert initial(670, 565) == edge
        move(42, 702)
        button(True)
        held = capture("01-start-held")
        assert held(10, 698) == press
        button(False)
        opened = capture("02-start-open")
        menu(opened, root)
        for y in (root+26, root+49, root+257):
            for i in range(5):
                for j in range(23):
                    assert (opened(194+i, y+j) == focus) == (7+i <= j < 16-i)
        for y, slot in [(26, 8), (49, 9), (80, 7), (103, 6), (126, 14)]:
            icon(opened, 13, root+y+3, slot, face)
        assert opened(10, 698) == press and opened(10, root+6) != focus
        keys("down", "down", "down")
        assert capture("03-open-file")(10, root + 83) == focus
        keys("down")
        assert capture("04-terminal")(10, root + 106) == focus

        # Hover and hold Apps while keyboard focus remains on Terminal.
        move(100, root + 37)
        over = capture("05-apps-hover")
        assert over(200, root + 37) == selected and over(10, root + 106) == focus
        button(True)
        pressed = capture("06-apps-press")
        assert pressed(200, root + 37) == colour("checked") and pressed(10, root + 106) == focus
        move(100, root + 60)
        button(False)
        canceled = capture("07-cancel-on-examples")
        menu(canceled, root)
        assert canceled(10, root + 106) == focus

        click(100, root + 60)
        examples = bottom - (12 * 23 + 8 + 6)
        menu(capture("08-examples"), examples)
        click(100, examples + 18)
        restored = capture("09-back")
        menu(restored, root)
        assert restored(200, root + 60) == selected

        keys("up", "right")
        apps = capture("10-apps")
        top = next(y for y in range(bottom) if apps(4, y) == light)
        menu(apps, top)
        keys("left")
        assert capture("11-back-apps")(10, root + 29) == focus
        keys("up", "up", "ret")
        actions = capture("12-power")
        menu(actions, power)
        icon(actions, 13, power+6, 11, face)
        assert actions(10, power+37) == focus
        def focused_row(x, y):
            # The top dotted line shows through transparent pixels of the icon.
            return focus if y == 0 and x % 2 else selected

        for i, slot in enumerate((39, 40, 41)):
            icon(actions, 13, power+37+i*23, slot, focused_row if i == 0 else face)
        keys("up", "ret")
        assert capture("13-power-restored")(10, root + 260) == focus
        click(340, bottom - 18)
        assert capture("14-outside")(4, bottom - 1) == held(4, bottom - 1)
        move(42, 702)
        button(True)
        move(340, bottom - 18)
        button(False)
        assert capture("15-start-canceled")(4, bottom - 1) == held(4, bottom - 1)
        keys("meta_l", "up", "ret", "esc")
        assert capture("16-escape-back")(10, root + 260) == focus
        keys("esc")
        assert capture("17-escape-closed")(4, bottom - 1) == held(4, bottom - 1)
        keys("meta_l", "up", "up", "ret")
        about = capture("18-about")
        assert about(407, 250) == face
        keys("esc", "slash", "slash", *"linux", "spc", "slash", *"missing", "ret")
        feedback = capture("19-run-error")
        icon(feedback, 180, 474, 38, face)
        assert all(feedback(x, 565) == edge for x in range(516, 604))
    print("Compact desktop, Start, input cancellation and Run feedback passed")
