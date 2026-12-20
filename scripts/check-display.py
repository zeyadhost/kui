"""Verify SVGA II drawing, xHCI absolute input, blanking and wake in a guest."""
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/display").resolve()
out.mkdir(exist_ok=True)
devices = ("-vga", "vmware", "-device", "qemu-xhci,id=xhci",
           "-device", "usb-tablet,bus=xhci.0")


def pixels(name):
    return subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-depth", "8", "rgb:-"])


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    with boot(temp,"svga",devices=devices,controls=True,captures=out,delay=.12) as (keys,snap,rpc):
        assert any(pixels("desktop"))
        keys("f3")
        time.sleep(.4)
        keys(*"standby", "ret")
        time.sleep(.5)
        assert not any(pixels("blank"))
        rpc("input-send-event", events=[
            {"type": "abs","data": {"axis": "x","value": 8192}},
            {"type": "abs","data": {"axis": "y","value": 8192}}])
        time.sleep(.4)
        assert any(pixels("awake"))
        log=(out/"svga.log").read_text()
        for marker in ("absolute tablet", "SVGA II rectangle fill completed",
                       "display asleep", "display awake"):
            assert marker in log, log
    print("SVGA II fill readback, display sleep and USB tablet wake passed")
