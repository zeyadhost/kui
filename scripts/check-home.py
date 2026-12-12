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
        command("ln -s /home/docs /tmp/work")
        command("cd /tmp/work")
        command("pwd")
        check("resolved", "/home/docs")
        command("echo alpha > log")
        command("echo beta >> log")
        command("chmod 600 log")
        command("guest whoami")
        command("guest cat log")
        command("status")
        check("ownership", "guest", "exit 1")
        command("mkdir /tmp/bind")
        command("mount --bind /home/docs /tmp/bind")
        command("recover /tmp/bind/log /tmp/copy")
        command("umount /tmp/bind")
        command("give 1042 /tmp/copy")
        command("clear")
        command("runas 1042 cat /tmp/copy")
        check("rescue", "alpha", "beta")
        command("ln log alias")
        command("ln -s alias symbolic")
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
        command("cat /home/docs/symbolic")
        command("greet")
        check("reboot", "alpha", "beta", "Hello from kui")
    # Read a real image produced by the guest with an independent decoder.
    before = disk.read_bytes()
    recovery = [sys.executable, "scripts/recover-home.py", str(disk)]
    subprocess.run([*recovery, "--extract", temp / "saved"], check=True)
    assert (temp / "saved/docs/log").read_bytes() == b"alpha\nbeta\n"
    assert (temp / "saved/docs/alias").samefile(temp / "saved/docs/log")
    link = temp / "saved/docs/symbolic"
    assert not link.is_symlink() and link.read_bytes() == b"alias"
    assert (temp / "saved/bin/greet").read_bytes().startswith(b"\x7fELF")
    assert disk.read_bytes() == before
    # Lose the most recent payload. A prior generation must still be usable.
    span = (len(before) // 512 - 1) // 2
    offsets = [512, (1 + span) * 512]
    generations = [int.from_bytes(before[i+8:i+16], "little") for i in offsets]
    assert min(generations) > 0
    victim = offsets[generations.index(max(generations))] + 512
    with disk.open("r+b") as image:
        image.seek(victim)
        image.write(bytes([before[victim] ^ 1]))
    result = subprocess.run([*recovery, "--extract", temp / "old"], check=True,
                            capture_output=True, text=True)
    assert f"Selected generation {min(generations)}" in result.stdout
    assert "checksum mismatch" in result.stderr
    assert (temp / "old/docs/log").read_bytes() == b"alpha\nbeta\n"
    print("Home volume, userspace and offline recovery checks passed")
