"""Exercise the interactive file browser, permissions and compiler across boots."""
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/home-tests").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ".": "dot", ">": "shift+dot", "-": "minus"}


def command(line):
    keys(*(codes.get(c, c) for c in line), "ret")
    time.sleep(.3)


def check(name, *expected):
    lines = rows(snap(name))
    print([line for line in lines if line], flush=True)
    for value in expected:
        assert any(value in line for line in lines), value


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    subprocess.run([sys.executable, "scripts/make-home.py", str(disk)], check=True)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home")
    with boot(temp, "write", devices=devices, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.45)
        command("files")
        check("browser", "Files", "Empty directory")
        keys("m", *"docs", "ret")
        check("mkdir", "docs")
        keys("ret")
        check("folder", "/home/docs")
        keys("q")
        time.sleep(.35)
        command("cd /home/docs")
        command("echo alpha > log")
        command("echo beta >> log")
        command("chmod 600 log")
        command("guest whoami")
        command("guest cat log")
        command("status")
        check("ownership", "guest", "exit 1")
        command("clear")
        command("tcc -static -o demo /usr/src/hello.c")
        time.sleep(.6)
        command("pkg install demo greet")
        command("greet")
        check("build", "Hello from kui")
        command("cd /")
        command("umount /home")
        command("mount /home")
        check("remount", "offline", "persistent")

    with boot(temp, "read", devices=devices, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.45)
        command("cat /home/docs/log")
        command("greet")
        check("reboot", "alpha", "beta", "Hello from kui")
    print("Home volume and userspace checks passed")
