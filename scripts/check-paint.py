"""Draw via the emulated mouse, save, and check the PPM in a new process."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/paint-tests").resolve()
out.mkdir(exist_ok=True)


def center(name):
    raw = subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-crop", "80x80+600+320",
                                   "+repage", "-depth", "8", "rgb:-"])
    colors = [raw[i:i+3] for i in range(0,len(raw),3)]
    paper = colors.count(bytes.fromhex("faf6e9"))
    ink = colors.count(bytes.fromhex("1a2738"))
    print(f"{name}  paper {paper}, ink {ink}", flush=True)
    assert paper > 5000
    return ink


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    with boot(temp, "draw", delay=.095, captures=out, controls=True) as (keys,snap,rpc):
        keys("f3")
        time.sleep(.4)
        keys(*"paint","ret")
        time.sleep(.45)
        assert center("empty") == 0
        for down in (True, False):
            rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
            time.sleep(.3)
        ink = center("drawn")
        assert ink > 12
        keys("s")
        time.sleep(.4)
        keys("q")
        time.sleep(.5)
        keys(*"paint","ret")
        time.sleep(.4)
        assert center("loaded") == ink
        keys("esc")
        time.sleep(.35)
        keys(*"paint","spc",*"check","ret")
        time.sleep(1)
        assert "Window checks passed" in runpy.run_path("scripts/terminal-cells.py")["rows"](snap("multi"))
        keys(*"pwd", "ret")
        assert "/" in runpy.run_path("scripts/terminal-cells.py")["rows"](snap("returned"))
    print("Userspace window, input and PPM persistence passed")
