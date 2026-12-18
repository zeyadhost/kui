"""Drive the built-in VM monitor without a bridge, credentials or network."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/pulse").resolve()
out.mkdir(exist_ok=True)
log = out / "pulse.log"


def wait(marker):
    for _ in range(80):
        if marker in log.read_text(errors="replace"):
            return
        time.sleep(.1)
    raise AssertionError(f"Missing {marker} in {log}")


def crop(frame, geometry):
    return subprocess.check_output([shutil.which("magick") or "convert", str(out / (frame + ".png")),
                                    "-crop", geometry, "-depth", "8", "gray:-"])


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "pulse", captures=out) as (keys, snap):
        keys("meta_l", "ret")
        time.sleep(.45)
        keys("slash", *"pulse", "ret")
        snap("module")
        keys("right")
        snap("schedule")
        assert "[TASK]" not in log.read_text()
        keys("ret")
        wait("[TASK] Scheduled 'pulse' @ 2Hz")
        time.sleep(2.3)
        snap("running")
        keys("tab", "ret")
        snap("review")
        keys("esc")
        wait("[REVIEW] Discarded task.pause")
        snap("discarded")
        keys("tab", "ret")
        snap("pause")
        keys("ret")
        wait("[REVIEW] Applied task.pause")
        time.sleep(1.25)
        snap("paused")
        time.sleep(1.25)
        snap("still")
        keys("tab", "ret")
        snap("resume")
        keys("ret")
        wait("[REVIEW] Applied task.resume")
        time.sleep(1.25)
        snap("resumed")
        keys("tab", "tab", "tab", "ret")
        snap("rate")
        keys("ret")
        wait("[REVIEW] Applied task.rate")
        time.sleep(1.25)
        snap("fast")
        keys("tab", "tab", "tab", "tab", "ret")
        snap("stop")
        keys("ret")
        wait("[REVIEW] Applied task.stop")
        time.sleep(1.25)
        snap("stopped")


# Compare only live fields, avoiding the pointer, system tray and heap graph.
calls = "75x16+914+248"
rate = "85x16+746+248"
assert crop("paused", calls) == crop("still", calls) != crop("resumed", calls)
assert crop("running", rate) == crop("discarded", rate) != crop("fast", rate)
assert crop("fast", rate) != crop("stopped", rate)
assert min(crop("running", "410x16+736+351")) < 120, "note under controls clipped"
assert "[openui] Error" not in log.read_text()
print("Pulse: install, discard, pause, stable counter, resume, rate and stop passed")
