"""Check the live terminal, VT resize notifications and scrollback on a disposable guest."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/terminal").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "'": "apostrophe", "\\": "backslash", "[": "bracket_left",
         ";": "semicolon", "-": "minus", "%": "shift+5"}


def pixels(image, geometry):
    return subprocess.check_output([shutil.which("magick") or "convert", str(image),
                                    "-crop", geometry, "+repage", "-depth", "8", "rgb:-"])


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
    with boot(temp, "terminal", captures=out, controls=True, delay=.09,
              devices=devices) as (keys, snap, rpc):
        def command(text):
            keys(*(codes.get(c, c) for c in text), "ret")
            time.sleep(.55)

        def move(x, y):
            rpc("input-send-event", events=[
                {"type": "abs", "data": {"axis": a, "value": round(v * 32767 / limit)}}
                for a, v, limit in [("x", x, 1279), ("y", y, 719)]])
            time.sleep(.25)

        def button(down):
            rpc("input-send-event", events=[
                {"type": "btn", "data": {"button": "left", "down": down}}])
            time.sleep(.3)

        def drag(x, y, end_x, end_y):
            move(x, y)
            button(True)
            move(end_x, end_y)
            button(False)

        def shell(name):
            return rows(snap(name), width=552, height=289, shell=True)

        keys("f3")
        time.sleep(.6)
        move(1040, 610)
        command("echo before")
        command(r"printf '\033[31mred \033[32mgreen \033[34mblue\033[0m\n'")
        color = snap("color")
        assert rows(color, shell=True)[5] == "red green blue"
        for x, ink in [(312, "f48789"), (344, "83c7ab"), (392, "80acdf")]:
            assert bytes.fromhex(ink) in pixels(color, f"24x16+{x}+256"), ink

        command("mg")
        assert "Mg: *scratch*" in rows(snap("mg"), shell=False)[18]
        drag(977, 549, 1105, 636)
        assert "Mg: *scratch*" in rows(snap("grow"), shell=False, height=440)[23]
        drag(1105, 636, 892, 473)
        assert "Mg: *scratch*" in rows(snap("shrink"), shell=False)[14]
        keys("ctrl+x", "ctrl+c")
        time.sleep(.8)
        restored = snap("quit")
        assert pixels(color, "552x102+312+171") == pixels(restored, "552x102+312+171")
        assert rows(restored, shell=True)[6:8] == ["kui:/$ mg", "kui:/$"]

        command("printf '%02000d' 1")
        assert shell("long")[:16] == ["0" * 69] * 15 + ["0" * 67 + "1"]
        command("seq 1000")
        time.sleep(1)
        tail = shell("tail")
        assert tail == list(map(str, range(985, 1001))) + ["kui:/$"], tail
        keys("pgup")
        assert shell("up") == list(map(str, range(975, 992)))
        drag(882, 428, 882, 178)
        assert shell("top")[:6] == rows(color, width=552, shell=True)[:6]
        drag(882, 188, 882, 445)
        assert shell("bottom") == tail
        move(882, 172)
        button(True)
        button(False)
        assert shell("arrow") == list(map(str, range(984, 1001)))
        move(882, 448)
        button(True)
        button(False)
        assert shell("return") == tail
        print("VT colors, Mg resize and restore, long line and 1000-line scrollback passed")
