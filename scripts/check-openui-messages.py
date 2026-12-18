"""Stream, edit, inspect the durable message and resume in a different VM."""
import json
from pathlib import Path
import runpy
import shutil
import socket
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
snapshots = runpy.run_path("scripts/recover-home.py")["snapshots"]
out = Path("build/message-tests").resolve()
out.mkdir(exist_ok=True)


def crop(name, bounds):
    return subprocess.check_output([shutil.which("magick") or "convert", str(out / (name + ".png")),
                                    "-crop", bounds, "-depth", "8", "rgb:-"])


def wait_line(log, marker, count=1):
    for _ in range(100):
        if log.read_text(errors="replace").count(marker) >= count:
            return
        time.sleep(.1)
    raise AssertionError(f"{marker} missing from {log}")


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    disk = temp / "home"
    prepare(disk, 4 * 1024**2)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home")
    state = temp / "state"
    blank = b"kui-widget-state-v1\n".ljust(262144, b"\0")
    state.write_bytes(blank)
    source = ['root = Window("Notebook", 480, 250, [field, echo, reference])',
              '$note = ""', 'field = TextField("Note", $note)',
              'echo = Text($note)', 'reference = Text("edited")']
    with boot(temp, "first", captures=out, manual_bridge=True, devices=devices) as (keys, snap):
        with socket.socket(socket.AF_UNIX) as uart:
            uart.connect(str(temp / "uart"))
            for line in ["KUI_SYNCED:1", "KUI_PONG", "KUI_BEGIN",
                         *("OUI:" + s for s in source), "KUI_END"]:
                uart.sendall((line + "\n").encode())
                time.sleep(.09)
            wait_line(out / "first.log", "[openui] message saved (persistent)")
            snap("original")
            keys("tab", *"edited", "tab")
            wait_line(out / "first.log", "[openui] message saved (persistent)", 2)
            time.sleep(.65)
            snap("edited")
    slots = snapshots(disk)
    raw = slots[max(slots)]["/home/.kui-openui/latest"].decode()
    body, context = raw.split("]]>openui:context\n")
    assert body == "]]>openui:content\n" + "\n".join(source) + "\n\n"
    assert context.endswith("\n]]>openui:end\n")
    assert json.loads(context.splitlines()[0]) == {"formState": {"$note": "edited"}}
    print("Independent /home reader verified framed program and edited state")
    # A fresh saved-tool disk and no bridge on the second boot.
    state.write_bytes(blank)
    with boot(temp, "second", captures=out, devices=devices) as (keys, snap):
        keys("esc", "slash", "slash", *"resume", "ret")
        snap("resumed")
        wait_line(out / "second.log", "[openui] message resumed")
    echo = "125x16+174+147"
    assert crop("original", echo) != crop("edited", echo)
    assert crop("edited", echo) == crop("resumed", echo)
    print("Fresh QEMU boot restored the edited value without COM1 or saved tools")

    # Separate RAM-only desktop for host errors and a real @Run mutation.
    with boot(temp, "tools", captures=out, manual_bridge=True) as (keys, snap):
        with socket.socket(socket.AF_UNIX) as uart:
            uart.connect(str(temp / "uart"))
            def reply(lines):
                for line in ["KUI_BEGIN", *("OUI:" + s for s in lines), "KUI_END"]:
                    uart.sendall((line + "\n").encode())
                    time.sleep(.09)
                time.sleep(1.0)

            uart.sendall(b"KUI_SYNCED:1\nKUI_PONG\n")
            reply(['root = Window("Failure", 480, 250, [data, reference])',
                   'bad = Query("missing", {}, "fallback")', 'data = Text(bad)',
                   'reference = Text("Error: bad - tool-not-found: missing")'])
            snap("failed")
            reply(['root = Window("Timer", 480, 250, [data, expected, state, run])',
                   'clock = Query("sys.info", {}, {pit_hz: 0})',
                   'update = Mutation("pit.set_hz", {hz: 120})',
                   'data = Text(clock.pit_hz)', 'expected = Text(120)',
                   'state = Text(update.status)', 'run = Button("Change", @Run(update))'])
            snap("before")
            keys("tab", "ret")
            snap("timer-review")
            assert "[timer] Rate set" not in (out / "tools.log").read_text()
            keys("ret")
            wait_line(out / "tools.log", "[timer] Rate set to 120 Hz")
            time.sleep(1.0)
            snap("after")

    # Match the independently painted reference to the native status line.
    # Chrome and content backgrounds differ, affecting antialiased edges.
    def ink(bounds):
        raw = crop("failed", bounds)
        return {i for i, red in enumerate(raw[::3]) if red < 110}

    expected = ink("230x16+174+115")
    actual = ink("230x16+168+181")
    assert expected and len(expected ^ actual) < len(expected) // 20
    value = "45x16+174+91"
    assert crop("before", value) != crop("after", value)
    assert crop("after", value) == crop("after", "45x16+174+115")
    assert crop("before", "85x16+174+139") != crop("after", "85x16+174+139")
    print("Native query failure visible and @Run refreshed sys.info from 100 to 120 Hz")
