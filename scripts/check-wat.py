"""Drive Wat with a real shell, an empty tagged home and no network or bridge."""
import runpy
import shutil
import subprocess
import tempfile
import time
from collections import Counter
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
snapshots = runpy.run_path("scripts/recover-home.py")["snapshots"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/wat").resolve()
out.mkdir(exist_ok=True)
guide = b"wat: guide mkdir=1 retry=0 typo=0"


def command(line):
    codes = {" ": "spc", "/": "slash", "-": "minus"}
    keys(*(codes.get(c, c) for c in line), "ret")
    time.sleep(.3)


def wait(marker, count=1):
    for _ in range(60):
        if log.read_bytes().count(marker) >= count:
            return
        time.sleep(.1)
    raise AssertionError(f"Missing {marker!r} x{count} in {log}")


def paper(path):
    # Find the ruled notebook inside the Compact frame, excluding the cursor,
    # chrome and single stray pixels. The buttons are anchored to the paper.
    rgb = subprocess.check_output([shutil.which("magick") or "convert", path,
                                   "-depth", "8", "rgb:-"])
    assert len(rgb) == 1280 * 720 * 3
    ink = bytes.fromhex("fbfaf6")
    starts = Counter()
    lines = []
    for y in range(720):
        row = rgb[y * 3840:(y + 1) * 3840]
        if row.count(ink) > 200:
            starts[row.find(ink) // 3] += 1
            lines.append(y)
    assert len(lines) > 120, f"No Wat paper in {path}"
    x, _ = starts.most_common(1)[0]
    return x, lines[-1] + 1


def gray(path, geometry):
    return subprocess.check_output([
        shutil.which("magick") or "convert", path, "-crop", geometry,
        "-colorspace", "Gray", "-depth", "8", "gray:-",
    ])


def click(offset):
    point(left + offset, bottom - 35)


def point(x, y):
    rpc("input-send-event", events=[
        {"type": "abs", "data": {"axis": "x", "value": round(x * 32767 / 1279)}},
        {"type": "abs", "data": {"axis": "y", "value": round(y * 32767 / 719)}}])
    time.sleep(.2)
    for down in (True, False):
        rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
        time.sleep(.2)


def verify_home():
    generations = snapshots(disk)
    files = generations[max(generations)]
    assert files["/home/sketch"] is None
    assert files["/home/.wat-guide"].strip() == b"WAT1 1 0 0"
    assert "/home/other" not in files


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    prepare(disk, 4 * 1024**2)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home",
               "-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0")
    opts = {"devices": devices, "delay": .1, "controls": True, "captures": out}
    with boot(temp, "repair", **opts) as (keys, snap, rpc):
        log = out / "repair.log"
        keys("f3")
        time.sleep(.4)
        command("cd /home/sketch")
        assert any("No such directory" in row for row in rows(snap("01-failed")))
        command("wat")
        wait(b"wat: sample ready")
        left, bottom = paper(snap("02-sample"))
        click(95)
        wait(b"wat: review")
        snap("03-review")
        keys("ret", "ret")
        assert b"wat: approved" not in log.read_bytes()
        click(95)
        wait(b"wat: cancelled")
        keys("esc")
        command("clear")
        command("cd /home/sketch")
        assert any("No such directory" in row for row in rows(snap("04-cancelled")))
        command("wat")
        wait(b"wat: sample ready", 2)
        click(95)
        wait(b"wat: review", 2)
        click(510)
        wait(b"wat: replay exit 0")
        time.sleep(.08)
        hop = out / "05-hop.png"
        try:
            rpc("screendump", filename=str(hop), format="png")
        except RuntimeError as error:
            if "format" not in str(error):
                raise
            ppm = out / "05-hop.ppm"
            rpc("screendump", filename=str(ppm))
            subprocess.run([shutil.which("magick") or "convert", str(ppm), str(hop)], check=True)
            ppm.unlink(missing_ok=True)
        time.sleep(.55)
        snap("05-fixed")
        before = gray(hop, "660x420+310+145")
        after = gray(out / "05-fixed.png", "660x420+310+145")
        assert sum(abs(a - b) > 20 for a, b in zip(before, after)) > 200, "duck did not hop"
        click(265)
        wait(guide)
        snap("06-field-guide")
        keys("esc", "esc")
        command("pwd")
        assert "/home/sketch" in rows(snap("07-replayed"))
        assert log.read_bytes().count(b"wat: approved") == 1
        assert log.read_bytes().count(b"wat: replay exit") == 1
    verify_home()
    print("Failed cd, inert Enter, Cancel, approved mkdir, duck hop and exact replay passed")

    with boot(temp, "reboot", **opts) as (keys, snap, rpc):
        log = out / "reboot.log"
        keys("f3")
        time.sleep(.4)
        command("pwd")
        assert "/" in rows(snap("08-fresh-shell"))
        command("cd /home/sketch")
        command("pwd")
        assert "/home/sketch" in rows(snap("09-persistent-folder"))
        command("cd /home/other")
        command("wat")
        wait(b"wat: sample ready")
        left, bottom = paper(snap("10-next-time"))
        click(265)
        wait(guide)
        snap("11-persistent-guide")
        assert b"wat: approved" not in log.read_bytes()
    verify_home()
    with boot(temp, "actions", **opts) as (keys, snap, rpc):
        log = out / "actions.log"
        keys("f3")
        time.sleep(.4)
        command("wat")
        assert any("no failed command" in r for r in rows(snap("12-no-failure")))
        for mode in ("wat", "wat-nebius"):
            command("clear")
            command("gateway " + mode)
            assert any("Wat requires a desktop" in r for r in rows(snap("13-blocked-" + mode)))

        # A successful intervening command leaves the failure available.
        # The existing folder gets an exact retry only, never another mkdir.
        command("cd /home/retry")
        command("mkdir /home/retry")
        command("wat")
        wait(b"wat: sample ready")
        left, bottom = paper(snap("14-retry"))
        click(95)
        wait(b"wat: review")
        snap("15-retry-review")
        click(510)
        wait(b"wat: replay exit 0")
        click(265)
        wait(b"wat: guide mkdir=1 retry=1 typo=0")
        keys("esc", "esc")
        command("pwd")
        assert "/home/retry" in rows(snap("16-retried"))

        command("pdw")
        command("wat")
        wait(b"wat: sample ready", 2)
        click(95)
        wait(b"wat: review", 2)
        snap("17-spelling-review")
        click(510)
        wait(b"wat: replay exit 0", 2)
        click(265)
        wait(b"wat: guide mkdir=1 retry=1 typo=1")
        snap("18-all-repairs")
        keys("esc", "esc")
        command("unknown")
        command("wat")
        wait(b"wat: sample ready", 3)
        paper(snap("19-explanation"))
        click(95)
        assert log.read_bytes().count(b"wat: review") == 2

        # Change just the shell epoch, leaving the cwd and target unchanged.
        # A click on the old review must no longer authorize the mkdir.
        command("cd /home/stale")
        command("wat")
        wait(b"wat: sample ready", 4)
        click(95)
        wait(b"wat: review", 3)
        keys("f3")
        command("pwd")
        point(911, 146)  # Minimize the focused 684px Terminal in Compact.
        paper(snap("20-old-review"))
        click(510)
        paper(snap("21-stale-refusal"))
        assert log.read_bytes().count(b"wat: approved") == 2
        assert log.read_bytes().count(b"wat: replay exit") == 2
    generations = snapshots(disk)
    assert "/home/stale" not in generations[max(generations)]
    assert generations[max(generations)]["/home/.wat-guide"] == b"WAT1 1 1 1\n"
    print("Blocked both internal modes, retried an existing path, corrected pdw, refused unknown and stale actions")
    for name in ("repair", "reboot", "actions"):
        data = (out / (name + ".log")).read_bytes()
        assert b"KUI_PROMPT:" not in data and b"/home/sketch" not in data and b"/home/other" not in data
    print("Tagged home retained the directory and one guide entry across a guest reboot")
