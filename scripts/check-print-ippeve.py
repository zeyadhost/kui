#!/usr/bin/env python3
"""Exercise the guest print command against CUPS's IPP Everywhere emulator."""
from pathlib import Path
import os
import re
import runpy
import shutil
import socket
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/print").resolve()
out.mkdir(exist_ok=True)
net = ("-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def wait_for_listener(process, port):
    deadline = time.monotonic() + 8
    while True:
        assert process.poll() is None, f"ippeveprinter exited with {process.returncode}"
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=.25):
                return
        except OSError:
            assert time.monotonic() < deadline, f"ippeveprinter did not listen on {port}"
            time.sleep(.05)


printer = shutil.which("ippeveprinter") or next(
    (str(path) for path in (Path("/usr/sbin/ippeveprinter"), Path("/usr/local/sbin/ippeveprinter")) if path.is_file()),
    None,
)
assert printer, "ippeveprinter is required for the realistic IPP fixture"
paper = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug/examples/openui-paper"
assert paper.is_file(), "build the openui-paper example first"
port = free_port()

with tempfile.TemporaryDirectory() as tmp, (out / "ippeveprinter.log").open("w") as log:
    temp = Path(tmp)
    spool = temp / "spool"
    spool.mkdir()
    process = subprocess.Popen([
        printer, "-p", str(port), "-d", str(spool), "-k",
        "-f", "image/pwg-raster", "-M", "HP", "-m", "LaserJet M15w",
        "-c", "/bin/true", f"kui-ipp-fixture-{port}",
    ], stdout=log, stderr=subprocess.STDOUT)
    try:
        wait_for_listener(process, port)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        with boot(temp, "print-ippeve", devices=net, delay=.085, captures=out) as (keys, snap):
            keys("f3")
            time.sleep(.45)
            cmd = f"print 10.0.2.2:{port} a4"
            keys(*({" ": "spc", ".": "dot", ":": "shift+semicolon"}.get(c, c) for c in cmd), "ret")
            deadline = time.monotonic() + 25
            while True:
                text = rows(snap("print-ippeve"))
                accepted = next((line for line in text if "IPP accepted job" in line), None)
                prefixes = ("Missing ", "HTTP status", "IPP status", "Invalid ",
                            "Truncated ", "Printer ", "Connection ")
                failure = next((line for line in text if line.startswith(prefixes)), None)
                assert not failure, (failure, text)
                if accepted:
                    break
                assert time.monotonic() < deadline, text
        match = re.search(r"IPP accepted job (\d+): (pending|held|processing|stopped|completed)", accepted)
        assert match, accepted
        job, state = int(match.group(1)), match.group(2)
        code = next(
            (m.group(1) for line in text
             if (m := re.fullmatch(r"600 dpi sgray_8 / code ([A-Z2-7]{8})", line))),
            None,
        )
        assert code, text

        expected = temp / "expected.pwg"
        subprocess.run([
            str(paper), "openui-core/examples/openui-paper/receipt.oui",
            "--media", "a4", "--code", code, "--file", str(expected),
        ], check=True, stdout=subprocess.DEVNULL)
        deadline = time.monotonic() + 8
        while True:
            copies = sorted(spool.glob(f"{job}-*.pwg"))
            if copies and copies[0].stat().st_size == expected.stat().st_size:
                break
            assert time.monotonic() < deadline, f"job {job} did not spool"
            time.sleep(.05)
        actual = copies[0].read_bytes()
        assert actual == expected.read_bytes(), "spooled raster differs from the host reference"
        assert len(list(spool.glob("*.pwg"))) == 1, "unexpected extra print job"
        shutil.copyfile(copies[0], out / "ippeve-a4.pwg")
        print(
            f"IPPEve accepted job {job}: {state}; exact {len(actual)} byte A4 raster for code {code}",
            flush=True,
        )
    finally:
        process.terminate()
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
