"""Open the shipped examples in KVM with no credentials or serial bridge."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/examples").resolve()
out.mkdir(exist_ok=True)
# Order in the Compact Start menu. Check acceptance as well as the preview.
examples = [
    ("synth", "[openui] message saved", "[DRV] Registered hardware driver 'pcspeaker'"),
    ("plasma", "[openui] message saved", "[VM] Loaded canvas module 'plasma'"),
    ("hardware", "[openui] message saved", None),
    ("theme", "[THEME] Previewing Fjord", "[THEME] Kept Fjord"),
    ("mixer", "[APP] Previewing Room Mixer", "[APP] Installed room-mixer"),
    ("watch", "[APP] Previewing Network Watch", "[APP] Installed network-watch"),
    ("stopwatch", "[APP] Previewing Stopwatch", "[APP] Installed stopwatch"),
    ("rescue", "[APP] Previewing Process Rescue", "[APP] Installed stopwatch"),
    ("offline", "[APP] Previewing Offline Desk", "[APP] Installed network-watch"),
    ("linux", "[APP] Previewing Text Tools", "[APP] Installed linux-tool"),
    ("workspace", "[SETUP] Previewing Audio Workspace", "[SETUP] Kept Audio Workspace"),
]


def wait(log, marker):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if marker.encode() in log.read_bytes():
            return
        time.sleep(.1)
    raise AssertionError(f"Missing {marker} in {log}")


def pixels(path):
    return subprocess.check_output([shutil.which("magick") or "convert", str(path),
                                    "-depth", "8", "rgb:-"])


def command(keys, text):
    keys("meta_l", "ret")
    time.sleep(.4)
    keys(*[{" ": "spc", "/": "slash", "-": "minus"}.get(c, c) for c in text], "ret")
    time.sleep(.6)


def run(index, name, preview, accepted):
    devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
    if name in ("mixer", "workspace", "synth"):
        devices += ("-audiodev", "none,id=audio", "-device", "intel-hda",
                    "-device", "hda-output,audiodev=audio")
    if name in ("watch", "offline"):
        devices += ("-netdev", "user,id=nic,restrict=on", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        log = out / (name + ".log")
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        with boot(temp, name, captures=out, devices=devices, controls=True, delay=.11) as (keys, snap, rpc):
            keys("meta_l", "down", "down", "right", *(["down"] * index), "ret")
            wait(log, preview)
            if accepted:
                snap(name + "-preview")
                assert accepted.encode() not in log.read_bytes()
                keys("ret")
                wait(log, accepted)
            if name == "hardware":
                time.sleep(1.5)  # Wait for snapshots, not just the initial window.
            if name in ("watch", "offline"):
                time.sleep(1.5)
                rpc("set_link", name="nic", up=False)
                wait(log, "[WATCH] Link down")
                if name == "offline":
                    wait(log, "Offline workspace: Offline Desk")
            path = snap(name)
            if name == "plasma":
                rgb = pixels(path)
                for colour in ("5cecce", "ffb55b"):
                    assert rgb.count(bytes.fromhex(colour)) >= 1000
            if name == "hardware":
                # A caption alone survives budget failure. Require an actual heap trace.
                assert pixels(path).count(bytes.fromhex("82b3a9")) > 250
                command(keys, "/linux")
                wait(log, "exited with status 0")
                snap("linux-program")
                command(keys, "/events")
                snap("events")
            if name == "mixer":
                command(keys, "/app edit room-mixer add a balance slider")
                snap("mixer-edit")
                keys("ret")
                wait(log, "[APP] Updated room-mixer (r2)")


if __name__ == "__main__":
    for index, item in enumerate(examples):
        run(index, *item)
