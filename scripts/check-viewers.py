#!/usr/bin/env python3
"""Boot the same kui.iso with an isolated state disk and the deterministic --demo bridge."""
import contextlib
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

out = Path("build/viewers").resolve()
out.mkdir(exist_ok=True)
iso = Path("build/kui.iso").resolve()


@contextlib.contextmanager
def boot(temp, label, image=None, demo=False, *, delay=.16, captures=None,
         nic="none", devices=(), controls=False, manual_bridge=False, observe=None,
         boot_iso=None, boot_usb=None, boot_input=None):
    qmp, uart = temp / "qmp", temp / "uart"
    for path in (qmp, uart):
        path.unlink(missing_ok=True)
    folder = captures or out
    log = folder / (label + ".log")
    args = ["qemu-system-x86_64", "-display", "none", "-m", "512M", "-smp", "2"]
    if boot_usb:
        assert not boot_iso
        firmware = Path(os.getenv("OVMF_DIR", "/usr/share/edk2/x64"))
        variables = shutil.copyfile(firmware/"OVMF_VARS.4m.fd", temp/"vars.fd")
        args += ["-drive", f"if=pflash,format=raw,readonly=on,file={firmware}/OVMF_CODE.4m.fd",
                 "-drive", f"if=pflash,format=raw,file={variables}",
                 "-device", "qemu-xhci,id=xhci",
                 "-drive", f"if=none,id=stick,aio=io_uring,format=raw,file={boot_usb}",
                 "-device", "usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=1"]
    else:
        args += ["-drive", f"file={boot_iso or iso},format=raw,if=none,id=boot,readonly=on,media=cdrom",
                 "-device", "ide-cd,drive=boot,bus=ide.1,unit=0,bootindex=1"]
    args += ["-drive", f"file={temp/'state'},format=raw,if=none,id=state",
             "-device", "ide-hd,drive=state,bus=ide.0,unit=1,serial=kui-widget-state",
             "-qmp", f"unix:{qmp},server=on,wait=off", "-nic", nic, *devices]
    if not os.getenv("KUI_TCG") and os.access("/dev/kvm", os.R_OK | os.W_OK):
        args += ["-enable-kvm", "-cpu", "host"]
    else:
        args += ["-accel", "tcg", "-cpu", "max"]
        delay = max(delay, .14)
    if image:
        args += ["-drive", f"file={image},format=raw,if=none,id=data,readonly=on,media=cdrom",
                 "-device", "ide-cd,drive=data,bus=ide.0,unit=0,serial=kui-data"]
    if demo or manual_bridge:
        args += ["-chardev", f"socket,id=uart,path={uart},server=on,wait=off,logfile={log}",
                 "-serial", "chardev:uart"]
    else:
        args += ["-serial", f"file:{log}"]
    bridge = None
    log.unlink(missing_ok=True)
    with subprocess.Popen(args) as vm, socket.socket(socket.AF_UNIX) as sock:
        try:
            if demo:
                bridge = subprocess.Popen([sys.executable, "-u", "bridge/bridge.py", "--demo"],
                                          env={**os.environ, "KUI_SOCK": str(uart), "OPENUI_API_KEY": ""})
            for _ in range(900):
                if vm.poll() is not None:
                    raise RuntimeError("QEMU exited")
                if log.exists() and (boot_input or b"KUI_HELLO" in log.read_bytes()):
                    break
                time.sleep(.1)
            else:
                raise RuntimeError(f"Boot timeout: {log}")
            sock.settimeout(5)
            sock.connect(str(qmp))
            stream = sock.makefile("rb")
            json.loads(stream.readline())

            def rpc(command, **kw):
                sock.sendall(json.dumps({"execute": command, "arguments": kw}).encode()+b"\n")
                while True:
                    obj = json.loads(stream.readline())
                    if "error" in obj:
                        raise RuntimeError(obj)
                    if "return" in obj:
                        return obj["return"]

            def keys(*codes):
                for code in codes:
                    rpc("send-key", keys=[{"type": "qcode", "data": k} for k in code.split("+")], **{"hold-time": 35})
                    time.sleep(delay)

            def snap(name):
                time.sleep(.35)
                path = folder / (name+".png")
                try:
                    rpc("screendump", filename=str(path), format="png")
                except RuntimeError as error:
                    if "format" not in str(error):
                        raise
                    ppm = folder / (name+".ppm")
                    rpc("screendump", filename=str(ppm))
                    subprocess.run([shutil.which("magick") or "convert", str(ppm), str(path)], check=True)
                    ppm.unlink(missing_ok=True)
                print(name, flush=True)
                return path

            rpc("qmp_capabilities")
            if boot_input:
                boot_input(keys, log)
            time.sleep(.8)
            with observe(vm, rpc, log) if observe else contextlib.nullcontext():
                yield (keys, snap, rpc) if controls else (keys, snap)
        finally:
            vm.terminate()
            if bridge:
                bridge.terminate()
                bridge.wait()


def park_pointer(rpc):
    # #14: present() erases the 12x19 pointer at (640, 360) before move_cursor()
    # redraws it. QMP can catch either frame. Move left of the viewer on both
    # boots so we still compare every pixel, including the rows under the pointer.
    for _ in range(5):
        rpc("input-send-event", events=[{"type": "rel", "data": {"axis": "x", "value": -110}}])
        time.sleep(.1)


def picker(keys):
    keys("meta_l", "down", "down", "down", "ret")


def reopen(keys, index):
    keys("meta_l", "down", "ret", *(["down"]*index), "ret")


def pixels(name, geometry):
    return subprocess.check_output([shutil.which("magick") or "convert", str(out / (name+".png")), "-crop", geometry,
                                    "-depth", "8", "rgb:-"])


def row_count(name, ink, csv=False):
    # Inspect all complete 20 px rows in the recessed table, excluding the CSV header.
    top = 244 + (20 if csv else 0)
    rows = 12 if csv else 13
    stride = 60 * 20 * 3
    data = pixels(name, f"60x{20*rows}+339+{top}")
    assert len(data) == rows * stride
    return sum(ink in data[i:i+stride] for i in range(0, len(data), stride))


def verify():
    from compact_pixels import colour

    def rgb(name):
        return colour(name).to_bytes(3, "big")

    # The selected file has an accent fill. Install has a neutral raised face
    # inside the single dark perimeter reserved for the default action.
    ink = rgb("ink")
    selected = pixels("02-grant", "1x1+700+305")
    primary = pixels("02-grant", "1x1+660+466")
    assert selected == rgb("accent") and primary == rgb("face")
    assert selected != primary
    assert pixels("02-grant", "140x1+655+458") == rgb("edge") * 140
    assert pixels("02-grant", "137x1+656+459") == rgb("highlight") * 137
    assert ink in pixels("02-grant", "110x16+670+462")
    for scene, expected in [("03-log", 13), ("04-search", 6), ("05-errors", 1),
                            ("11-log-offline", 1), ("07-csv", 12),
                            ("08-filter", 4), ("12-csv-offline", 4),
                            ("15-regranted", 4)]:
        actual = row_count(scene, ink, "csv" in scene or scene in ("08-filter", "15-regranted"))
        assert actual == expected, (scene, actual, expected)
    # Compare the entire table and all the filter glyphs, stopping before the caret.
    for a, b, width in [("05-errors", "11-log-offline", 17), ("08-filter", "12-csv-offline", 25)]:
        for bounds in ("618x264+331+242", f"{width}x16+392+209"):
            initial = pixels(a, bounds)
            assert ink in initial and initial == pixels(b, bounds), (a, b, bounds)
    locate = pixels("13-missing", "132x28+330+266")
    assert ink in locate
    for scene in ("13-missing", "14-replaced", "17-other-still-blocked"):
        assert pixels(scene, "132x28+330+266") == locate
        assert pixels(scene, "230x90+350+330") == rgb("face") * (230 * 90)
    requests = re.findall(r"^KUI_VIEWER:.*$", (out/"install.log").read_text(), re.MULTILINE)
    assert requests == ["KUI_VIEWER:1:log", "KUI_VIEWER:2:csv"], requests
    for label in ("offline", "missing", "replaced"):
        assert "KUI_VIEWER:" not in (out/(label+".log")).read_text()
    print("Viewer QEMU checks passed")


def run(temp):
    with (temp/"state").open("wb") as state:
        state.write(b"kui-widget-state-v1\n")
        state.truncate(256*1024)
    image = temp / "data.iso"
    subprocess.run([sys.executable, "scripts/make-data.py", str(image)], check=True)
    def fingerprints():
        return [hashlib.sha256(path.read_bytes()).hexdigest() for path in (iso, image)]
    before = fingerprints()
    with boot(temp, "install", image, True, controls=True) as (keys, snap, rpc):
        park_pointer(rpc)
        snap("00-boot")
        picker(keys)
        snap("01-pick")
        keys("tab", "tab", "ret")
        snap("02-grant")
        keys("tab", "ret")
        snap("03-log")
        keys("tab", *"api")
        snap("04-search")
        keys("tab", "spc")
        snap("05-errors")
        picker(keys)
        keys("tab", "ret")
        snap("06-csv-grant")
        keys("tab", "tab", "ret")
        snap("07-csv")
        keys("tab", *"west", "ret")
        snap("08-filter")
    with boot(temp, "offline", image, controls=True) as (keys, snap, rpc):
        park_pointer(rpc)
        snap("09-reboot")
        keys("meta_l","down","ret")
        snap("10-apps")
        keys("ret")
        snap("11-log-offline")
        reopen(keys, 1)
        snap("12-csv-offline")
    with boot(temp, "missing") as (keys, snap):
        reopen(keys, 0)
        snap("13-missing")
    other = temp/"other.iso"
    subprocess.run([sys.executable,"scripts/make-data.py",str(other)],check=True)
    with boot(temp, "replaced", other) as (keys, snap):
        reopen(keys, 1)
        snap("14-replaced")
        keys("tab", "ret", "tab", "ret", "tab", "tab", "ret")
        snap("15-regranted")
        keys("tab", "tab", "ret")
        keys("meta_l","down","ret")
        snap("16-removed")
        keys("ret")
        snap("17-other-still-blocked")
    assert before == fingerprints(), "Boot or data image changed"
    print("Unchanged boot and data SHA-256:", *before)
    verify()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp))
