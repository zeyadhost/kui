"""Mount tagged USB media after boot, detach cleanly and attach a second drive."""
from pathlib import Path
import runpy
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
recover = runpy.run_path("scripts/recover-home.py")["snapshots"]
out = Path("build/hotplug").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ">": "shift+dot"}


def command(text):
    keys(*(codes.get(c, c) for c in text), "ret")
    time.sleep(.4)


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    devices = ["-device", "qemu-xhci,id=xhci"]
    for name in ("first", "second"):
        prepare(temp / name, 32 * 1024**2)
        devices.extend(["-drive", f"file={temp/name},format=raw,if=none,id={name}"])
    prepare(temp / "lost", 4 * 1024**2)
    untouched = b"unrelated media".ljust(2 * 1024**2,b"\0")
    (temp / "other").write_bytes(untouched)
    for name in ("lost","other"):
        devices.extend(["-drive", f"file={temp/name},format=raw,if=none,id={name}"])
    with boot(temp, "usb", devices=devices, delay=.10, captures=out, controls=True) as (keys, snap, rpc):
        keys("f3")
        time.sleep(.5)
        for name in ("first", "second"):
            rpc("device_add", driver="usb-storage", id=name+"usb", bus="xhci.0", drive=name)
            time.sleep(1.5)
            command("clear")
            command("mount /home")
            command(f"echo {name} > /home/tag")
            command("umount /home")
            lines = rows(snap(name))
            print([s for s in lines if s], flush=True)
            for label in ("persistent", "offline"):
                assert any(label in line for line in lines)
            rpc("device_del", id=name+"usb")
            time.sleep(1)
        # The replacement occupies the same root port but has a distinct
        # identity. The old mount must never send pending writes to it.
        rpc("device_add", driver="usb-storage", id="lostusb", bus="xhci.0", drive="lost")
        time.sleep(1.5)
        command("clear")
        command("mount /home")
        command("echo before > /home/safe")
        command("sync")
        rpc("device_del", id="lostusb")
        time.sleep(1)
        rpc("device_add", driver="usb-storage", id="otherusb", bus="xhci.0", drive="other")
        time.sleep(1.5)
        command("echo after > /home/safe")
        command("sync")
        lines = rows(snap("loss"))
        print([s for s in lines if s], flush=True)
        assert any("Check /home disk" in line for line in lines)
        command("recover /home/safe /tmp/rescue")
        command("clear")
        command("cat /tmp/rescue")
        assert "after" in rows(snap("rescue"))
    assert (temp / "other").read_bytes() == untouched
    versions = recover(temp / "lost")
    assert versions[max(versions)] == {"/home/safe": b"before\n"}
    for name in ("first", "second"):
        versions = recover(temp / name)
        assert versions[max(versions)] == {"/home/tag": (name+"\n").encode()}
    print("USB hotplug, media replacement and expanded home recovery passed")
