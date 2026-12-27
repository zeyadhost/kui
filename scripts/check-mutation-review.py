"""Exercise native mutation review over the real serial stream and QMP input."""
import re
import runpy
import shutil
import socket
import subprocess
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/mutation-review").resolve()
out.mkdir(exist_ok=True)
devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
log = out / "review.log"


def send(*lines):
    for line in lines:
        uart.sendall((line + "\n").encode())
        time.sleep(.09)


def reply(*lines):
    send("KUI_BEGIN", *("OUI:" + line for line in lines), "KUI_END")
    time.sleep(.45)


def receipt():
    # QEMU sends a packet per serial byte. Drain the bridge socket so
    # guest writes cannot stall mid-receipt when its queue fills.
    try:
        while uart.recv(4096, socket.MSG_DONTWAIT):
            pass
    except BlockingIOError:
        pass
    return log.read_text(errors="replace")


def wait_for(line, count=1):
    # Serial bytes and QMP use different sockets. Wait for the guest's
    # receipt rather than assuming a screenshot implies the line is flushed.
    for _ in range(100):
        if receipt().count(line) >= count:
            return
        time.sleep(.1)
    raise AssertionError(f"missing {line!r} x{count} in {log}")


def pixels(name):
    return subprocess.check_output([shutil.which("magick") or "convert",
                                    str(snap(name)), "-depth", "8", "rgb:-"])


def region(frame, x, y, w, h):
    return b"".join(frame[(row*1280+x)*3:(row*1280+x+w)*3] for row in range(y, y+h))


INK = bytes.fromhex("f3f5f6")
FACE = bytes.fromhex("373b3f")
EDGE = bytes.fromhex("0c0e10")


def check_approve(frame):
    # Approve has a one-pixel default border outside the raised face.
    for y in (232, 255):
        assert region(frame, 428, y, 88, 1) == EDGE * 88
    for x in (428, 515):
        assert region(frame, x, 232, 1, 24) == EDGE * 24
    assert region(frame, 429, 233, 85, 1) == bytes.fromhex("777f85") * 85
    assert region(frame, 434, 241, 4, 4) == FACE * 16
    assert INK in region(frame, 446, 236, 50, 16)


def click(x, y):
    rpc("input-send-event", events=[
        {"type": "abs", "data": {"axis": "x", "value": round(x * 32767 / 1279)}},
        {"type": "abs", "data": {"axis": "y", "value": round(y * 32767 / 719)}}])
    time.sleep(.25)
    for down in (True, False):
        rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
        time.sleep(.25)


with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as uart:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "review", captures=out, manual_bridge=True,
              devices=devices, controls=True) as (keys, snap, rpc):
        uart.connect(str(temp / "uart"))
        send("KUI_SYNCED:1", "KUI_PONG")
        # This prefix keeps the listing on one line until the batch adds /a and /b.
        view = 'root = Window("Notes", 480, 250, [Text("Document preview"), Text("Current files: [" + @Join(Query("sys.files", {}), ", ") + "]")])'
        # Rejected evaluation must never stage the preceding valid write.
        reply('root = Window("Partial", 440, 260, [Text("Visible")])',
              'save = FsWrite("/denied", "bad")', 'cycle = cycle')
        failed = pixels("evaluation-error")
        assert INK in region(failed, 176, 257, 400, 16)
        keys("ret")
        snap("error-after-enter")
        assert "[REVIEW]" not in receipt() and "[VFS] Wrote /denied" not in receipt()
        write = 'save = FsWrite("/note", "one")'
        send("KUI_BEGIN", "OUI:" + view, "OUI:" + write)
        snap("streaming")
        assert "[VFS] Wrote /note" not in receipt()
        send("KUI_END")
        held = pixels("held")
        # The native Approve action and the document itself are visible.
        check_approve(held)
        preview = region(held, 176, 96, 120, 16)
        assert INK in preview and FACE in preview
        assert "[VFS] Wrote /note" not in receipt()
        keys("ret")
        wait_for("[REVIEW] Approved 1 change, applied 1")
        approved = pixels("approved")
        assert preview == region(approved, 176, 96, 120, 16)
        # Query("sys.files") gains the /note suffix only after approval.
        assert region(held, 574, 120, 45, 16) != region(approved, 574, 120, 45, 16)
        assert receipt().count("[VFS] Wrote /note") == 1
        reference = re.search(r"Approved 1 change, applied 1 \(([a-f0-9]{8})\)", receipt()).group(1)
        replay = f"[REVIEW] Already approved 1 change, not re-applied ({reference})"
        reply(view, write)
        wait_for(replay)
        duplicate = pixels("duplicate")
        assert region(approved, 176, 96, 448, 90) == region(duplicate, 176, 96, 448, 90)
        assert receipt().count("[VFS] Wrote /note") == 1
        reply(view, write.replace("one", "two"))
        changed = pixels("changed")
        check_approve(changed)
        keys("esc")
        wait_for("[REVIEW] Discarded")
        discarded = pixels("discarded")
        # Discard replaces Ready and hides Save for this reply only.
        ready = region(approved, 165, 189, 150, 18)
        save = region(approved, 536, 148, 88, 24)
        assert bytes.fromhex("c1c8cc") in ready and INK in save
        assert region(discarded, 165, 157, 150, 18) != ready
        assert region(discarded, 536, 148, 88, 24) != save
        assert "[REVIEW] Discarded" in receipt() and receipt().count("[VFS] Wrote /note") == 1
        reply(view, 'a = FsWrite("/a", "a")', 'b = FsWrite("/b", "b")')
        snap("multiple")
        keys("ret")
        assert "[VFS] Wrote /a" not in receipt()
        keys("right")
        snap("last")
        keys("ret")
        wait_for("[REVIEW] Approved 2 changes, applied 2")
        batch = pixels("batch")
        # The directory listing wraps to a second line after these writes.
        assert INK in region(batch, 176, 136, 448, 16)
        assert region(batch, 165, 205, 150, 18) == ready
        assert region(batch, 536, 164, 88, 24) == save
        assert receipt().count(replay) == 1
        assert "[VFS] Wrote /a" in receipt() and "[VFS] Wrote /b" in receipt()
        # A rejected write stays unapproved. Exercise both pointer actions.
        reply(view, write.replace("one", "two"))
        click(560, 250)
        wait_for("[REVIEW] Discarded", 2)
        assert receipt().count("[VFS] Wrote /note") == 1
        reply(view, write.replace("one", "two"))
        click(470, 250)
        wait_for("[VFS] Wrote /note", 2)

        # The shipped PC-speaker example declares a real HardwareDriver.
        demos = runpy.run_path("bridge/bridge.py")["DEMO_FALLBACKS"]
        reply(*demos["synth"].splitlines())
        snap("synth-preview")
        driver = "[DRV] Registered hardware driver 'pcspeaker'"
        assert driver not in receipt()
        keys("ret")
        wait_for(driver)
        snap("synth-approved")

        reply(view, 'palette = Theme("#126864", "#edf3f2", "#006c65", "#172f33")')
        wait_for("[THEME] Mutated")
        assert receipt().count("[REVIEW] Approved") == 4
        print("Mutation preview, keyboard, pointer, replay, changed content, Synth and Theme passed")

        # A computed direct syscall has the same gate as a named Mutation.
        # The second syscall must neither run on discard nor inherit consent.
        reply('root = Window("Clock", 480, 250, [go])',
              '$tool = "pit.set_hz"',
              'go = Button("Change", Action([@Syscall($tool, {hz: 150}), @Syscall($tool, {hz: 200})]))')
        keys("tab", "ret")
        snap("timer-held")
        assert "[timer] Rate set" not in receipt()
        keys("esc")
        wait_for("[REVIEW] Discarded pit.set_hz")
        keys("tab", "ret")
        snap("timer-again")
        assert "[timer] Rate set" not in receipt()
        keys("ret")
        wait_for("[timer] Rate set to 150 Hz")
        snap("timer-second")
        keys("esc")
        wait_for("[REVIEW] Discarded pit.set_hz", 2)
        assert receipt().count("[timer] Rate set") == 1
        print("Dynamic @Syscall timer edits each needed their own approval")
