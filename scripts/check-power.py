"""Confirm that the real Start menu powers down and restarts distinct QEMU guests."""
import runpy
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/power").resolve()
out.mkdir(exist_ok=True)

for label, action, select in (("shutdown", "Shut down", []), ("restart", "Restart", ["down"])):
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        log = out / (label + ".log")
        # Keep QEMU alive after shutdown so QMP can distinguish it from reset.
        with boot(temp, label, captures=out, controls=True, devices=("-no-shutdown",)) as (keys, snap, rpc):
            def dialog(select=select):
                keys("meta_l", "up", "ret", *select, "ret")

            dialog()
            keys("esc")
            assert "power:" not in log.read_text(errors="replace")
            dialog()
            keys("y")
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                status = rpc("query-status")["status"]
                serial = log.read_text(errors="replace")
                boots = serial.count("KUI_HELLO")
                if status == "shutdown" or boots > 1:
                    break
                time.sleep(.15)
            else:
                snap(label + "-timeout")
                raise RuntimeError(f"{label} timed out in {status}\n{serial[-800:]}")
            assert f"power: {action}" in serial, serial[-800:]
            if label == "shutdown":
                assert status == "shutdown" and boots == 1, (status, boots)
            else:
                assert status == "running" and boots == 2, (status, boots)
            print(f"{action} passed ({status}, {boots} boot(s))", flush=True)
