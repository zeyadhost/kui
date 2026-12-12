"""Create a directory in the graphical file manager and verify it from the shell."""
from pathlib import Path
import runpy
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/files-tests").resolve()
out.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory() as folder:
    temp=Path(folder)
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    with boot(temp,"desktop",captures=out,delay=.14,controls=True,
              devices=("-device","qemu-xhci,id=xhci","-device","usb-tablet,bus=xhci.0")) as (keys,snap,rpc):
        keys("f3")
        time.sleep(.5)
        keys(*"files","spc","minus","g","ret")
        time.sleep(.65)
        snap("empty")
        # The centered 488 pixel client has New dir at (487, 227).
        rpc("input-send-event",events=[
            dict(type="abs",data=dict(axis="x",value=12477)),
            dict(type="abs",data=dict(axis="y",value=10345))])
        time.sleep(.2)
        for pressed in (True,False):
            rpc("input-send-event",events=[
                dict(type="btn",data=dict(button="left",down=pressed))])
            time.sleep(.2)
        keys(*"projects","ret")
        time.sleep(.25)
        keys("ret")
        snap("project")
        keys("m",*"notes","ret")
        snap("notes")
        keys("q")
        time.sleep(.45)
        keys(*"ls","spc","slash",*"home","slash",*"projects","ret")
        lines=rows(snap("check"))
        assert "notes/" in lines,lines
    print("Graphical file operations verified from the native shell")
