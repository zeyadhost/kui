"""Exercise the native popup with disposable values. Never load host credentials."""
import runpy
import secrets
import shutil
import struct
import subprocess
import tempfile
import time
from pathlib import Path

view = runpy.run_path("scripts/check-viewers.py")
boot = view["boot"]
snapshots = runpy.run_path("scripts/recover-home.py")["snapshots"]


def open_popup(keys):
    keys("meta_l", "ret")
    time.sleep(.3)
    keys("slash", "k", "e", "y", "s", "ret")
    time.sleep(.35)


def verify_disk(disk, provider, value):
    files = snapshots(disk)
    path = "/home/.kui-keys/" + provider
    assert secrets.compare_digest(files[max(files)][path], value)
    # Check UID, GID and mode on the winning snapshot independently.
    sectors = disk.stat().st_size // 512
    slot = max(files) % 2
    with disk.open("rb") as raw:
        raw.seek(512 * (1 + slot * ((sectors - 1) // 2)))
        length = struct.unpack_from("<I", raw.read(512), 16)[0]
        catalog = raw.read(length)
    for name, mode in [("/home/.kui-keys", 0o40700), (path, 0o100600)]:
        i = catalog.index(name.encode()) - 48
        assert struct.unpack_from("<4I", catalog, i) == (mode, 0, 0, len(name))


def enter(keys, provider, value):
    open_popup(keys)
    if provider == "nebius":
        keys("tab")
    keys(*value.decode(), "ret", "esc")
    time.sleep(.4)


def region(path, geometry):
    return subprocess.check_output([shutil.which("magick") or "convert", path,
                                    "-crop", geometry, "-depth", "8", "rgb:-"])


def field(snap, label):
    return region(snap(label), "210x28+395+338")


def verify(temp):
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    runpy.run_path("scripts/make-home.py")["prepare"](disk, 4 * 1024**2)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home")
    first, second, rejected = [secrets.token_hex(8).encode() for _ in range(3)]
    with boot(temp, "edit", devices=devices, captures=temp, controls=True, delay=.105) as (keys, snap, rpc):
        view["park_pointer"](rpc)
        open_popup(keys)
        empty = field(snap, "empty")
        keys(*rejected.decode())
        masked = field(snap, "masked")
        assert masked != empty
        keys("f2", "f2", "esc")  # never capture a revealed value
        open_popup(keys)
        assert field(snap, "cancelled") == empty
        keys(*first.decode())
        assert field(snap, "masked-again") == masked
        keys("ret")
        assert field(snap, "saved") == empty
        keys(*rejected.decode(), "spc", "ret")
        assert field(snap, "invalid") == empty
        keys(*rejected.decode(), "tab")
        assert field(snap, "switched") == empty
        keys(*second.decode(), "ret", "esc")
    verify_disk(disk, "monid", first)
    verify_disk(disk, "nebius", second)
    assert rejected not in disk.read_bytes()
    print("Masked pixels, dismiss, invalid entry, provider switch and private modes passed")
    with boot(temp, "replace", devices=devices, captures=temp, delay=.105) as (keys, snap):
        enter(keys, "monid", second)
        open_popup(keys)
        keys("tab", "delete", "delete", "esc")
    verify_disk(disk, "monid", second)
    versions = snapshots(disk)
    assert "/home/.kui-keys/nebius" not in versions[max(versions)]
    with boot(temp, "ram", captures=temp, delay=.105) as (keys, snap):
        open_popup(keys)
        before = region(snap("no-home"), "480x20+393+379")
        keys(*rejected.decode(), "ret")
        assert region(snap("refused"), "480x20+393+379") == before
        assert field(snap, "refused-clear") == empty
    for log in temp.glob("*.log"):
        assert all(v not in log.read_bytes() for v in (first, second, rejected))
    print("Reboot, change, forget, RAM-only refusal and serial checks passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        verify(Path(folder))
