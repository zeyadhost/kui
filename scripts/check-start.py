"""Run make iso && python3 scripts/check-start.py. Inspect captures in build/start."""
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/start").resolve()
out.mkdir(exist_ok=True)
devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
focus, selected, hover, press = 0x006C65, 0xB9E4DB, 0xD5EEE8, 0x9BD6CA
width, height = 1280, 720
bottom = height - 36
root = bottom - (10 * 28 + 3 * 8 + 8)
power = bottom - (4 * 28 + 8 + 8)


def capture(name):
    data = subprocess.check_output(["magick", str(snap(name)), "-depth", "8", "rgb:-"])
    assert len(data) == width * height * 3

    def pixel(x, y):
        i = (y * width + x) * 3
        return int.from_bytes(data[i:i+3], "big")

    return pixel


def menu(pixel, top):
    # One 288px perimeter, flush with the work area's bottom edge.
    border = pixel(4, bottom - 1)
    assert border != pixel(5, bottom - 2)
    assert all(pixel(x, top) == border for x in range(4, 292))
    assert all(pixel(x, y) == border for x in (4, 291) for y in range(top, bottom))
    assert pixel(292, top) != border and pixel(4, top - 1) != border


def chevron(pixel, x, y, ink, *, left=False):
    # Check the full 16x16 mask. A text arrow has different coverage.
    for j in range(16):
        offset = min(j, 15-j) - 3
        expected = set()
        if offset >= 0:
            start = 9-offset if left else 5+offset
            expected = {start, start+1}
        assert {i for i in range(16) if pixel(x+i, y+j) == ink} == expected, (x, y, j)


def move(x, y):
    rpc("input-send-event", events=[
        dict(type="abs", data=dict(axis="x", value=round(x * 32767 / (width - 1)))),
        dict(type="abs", data=dict(axis="y", value=round(y * 32767 / (height - 1))))])
    time.sleep(.2)


def button(down):
    rpc("input-send-event", events=[dict(type="btn", data=dict(button="left", down=down))])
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
        # Verify the visible ink, independently of the underlying cell origins.
        for i in range(5):
            top = 10 + 76*i
            ink = [y for y in range(top, top+32)
                   if any(initial(x, y) == 0xF6FCFA for x in range(36, 68))]
            assert (min(ink), max(ink)) == (top+2, top+29), (i, ink)
        # A flat unboxed tray, a single top rule, and no black label shadow.
        assert all(initial(x, bottom) == 0x748A8C for x in range(width))
        assert all(initial(x, bottom + 4) == 0xDFE9E8 for x in range(1128, 1276))
        assert all(initial(x, y) != 0 for x in range(4, 100) for y in range(45, 63))
        assert initial(117, 26) == 0x254B50 and initial(117, 465) == 0xD5E2E1
        assert initial(117, 456) == 0x126864
        # The final scanline of every Run action is inside its client clip.
        assert initial(670, 622) == 0x748A8C
        move(42, 702)
        button(True)
        held = capture("01-start-held")
        assert held(10, 693) == press
        button(False)
        opened = capture("02-start-open")
        menu(opened, root)
        for y in (root+38, root+66, bottom-26):
            chevron(opened, 264, y, 0x475F62)
        assert opened(10, 693) == selected and opened(8, root + 18) != focus
        keys("down", "down", "down")
        assert capture("03-open-file")(8, root + 110) == focus
        keys("down")
        assert capture("04-terminal")(8, root + 138) == focus

        # Hover and hold Apps while keyboard focus remains on Terminal.
        move(100, root + 46)
        over = capture("05-apps-hover")
        assert over(200, root + 46) == hover and over(8, root + 138) == focus
        button(True)
        pressed = capture("06-apps-press")
        assert pressed(200, root + 46) == press and pressed(8, root + 138) == focus
        move(100, root + 74)
        button(False)
        canceled = capture("07-cancel-on-examples")
        menu(canceled, root)
        assert canceled(8, root + 138) == focus

        click(100, root + 74)
        examples = bottom - (12 * 28 + 8 + 8)
        menu(capture("08-examples"), examples)
        click(100, examples + 18)
        restored = capture("09-back")
        menu(restored, root)
        assert restored(200, root + 74) == selected

        keys("up", "right")
        apps = capture("10-apps")
        top = next(y for y in range(bottom) if apps(4, y) == apps(4, bottom - 1))
        menu(apps, top)
        keys("left")
        assert capture("11-back-apps")(8, root + 46) == focus
        keys("up", "up", "ret")
        actions = capture("12-power")
        menu(actions, power)
        chevron(actions, 16, power+10, 0x172F33, left=True)
        assert actions(8, power + 54) == focus
        # Compare glyph masks independently of row fill and focus.
        icons = {tuple(actions(x, y) == 0x172F33 for x in range(16, 32)
                       for y in range(c - 8, c + 8)) for c in range(power + 54, bottom, 28)}
        assert len(icons) == 3 and all(any(mask) for mask in icons)
        keys("up", "ret")
        assert capture("13-power-restored")(8, bottom - 18) == focus
        click(340, bottom - 18)
        assert capture("14-outside")(4, bottom - 1) == held(4, bottom - 1)
        move(42, 702)
        button(True)
        move(340, bottom - 18)
        button(False)
        assert capture("15-start-canceled")(4, bottom - 1) == held(4, bottom - 1)
        keys("meta_l", "up", "ret", "esc")
        assert capture("16-escape-back")(8, bottom - 18) == focus
        keys("esc")
        assert capture("17-escape-closed")(4, bottom - 1) == held(4, bottom - 1)
        keys("meta_l", "up", "up", "ret")
        about = capture("18-about")
        assert about(407, 250) == 0xEDF3F2
        keys("esc", "slash", "slash", *"linux", "spc", "slash", *"missing", "ret")
        feedback = capture("19-run-error")
        assert any(feedback(x, y) == 0xA03535 for y in range(573, 589) for x in range(137, 153))
        assert all(feedback(x, 622) == 0x006C65 for x in range(511, 599))
    print("Compact desktop, Start, input cancellation and Run feedback passed")
