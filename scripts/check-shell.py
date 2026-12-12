"""Exercise the native Terminal via QMP without a bridge, using a disposable disk."""
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/shell").resolve()
out.mkdir(exist_ok=True)
codes = {"$":"shift+4", "?":"shift+slash", "-":"minus", " ": "spc", "/": "slash", ".": "dot", "|": "shift+backslash",
         ">": "shift+dot", "<": "shift+comma", "&": "shift+7", "'": "apostrophe"}

rows = runpy.run_path("scripts/terminal-cells.py")["rows"]

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    image = temp / "disk.iso"
    extra = temp / "say.elf"
    extra.write_bytes(Path("build/iso_root/boot/linux-echo.elf").read_bytes())
    subprocess.run([sys.executable, "scripts/make-data.py", str(image), "--include", str(extra)], check=True)
    original = image.read_bytes()
    with boot(temp,"terminal",image,delay=.085,captures=out) as (keys,snap):
        def command(s):
            keys(*(codes.get(c,c) for c in s),"ret")
            time.sleep(.22)

        def check(label,*expected):
            text=rows(snap(label))
            print("\n".join(text),flush=True)
            for value in expected:
                assert value in text, (label,value)

        keys("f3")
        time.sleep(.4)
        snap("prompt")
        command("clear")
        command("login")
        command("echo hello | uppercase > /tmp/out")
        command("cat /tmp/out")
        check("login", "HELLO")
        command("sleep 30 &")
        command("fg")
        time.sleep(.4)
        keys("ctrl+z")
        time.sleep(.55)
        command("jobs")
        text = rows(snap("ash-stopped"))
        assert any("Stopped" in line for line in text), text
        command("fg")
        time.sleep(.4)
        keys("ctrl+c")
        time.sleep(.45)
        command("echo $?")
        check("ash-interrupted", "130")
        command("exit")
        command("clear")
        command("edit /tmp/draft")
        keys("a", "b", "c", "left", "x", "ctrl+e", "ret", "ctrl+s")
        text = rows(snap("edit"))
        print(text, flush=True)
        assert "abxc" in text
        keys("ctrl+q")
        time.sleep(.35)
        command("cat /tmp/draft")
        check("saved", "abxc")
        command("clear")
        command("sleep 60")
        keys("ctrl+z")
        command("jobs")
        text = rows(snap("stopped"))
        print(text, flush=True)
        pid = next(re.match(r"\[(\d+)\] stopped", s)[1] for s in text if "] stopped" in s)
        assert sum("] stopped" in s for s in text) == 2
        command("clear")
        command("bg " + pid)
        command("jobs")
        check("continued", "[" + pid + "] sleep 60")
        command("fg " + pid)
        keys("ctrl+c")
        command("status")
        check("interrupted", "130")
        command("clear")
        command("echo sixteen" + "|cat" * 14 + "|uppercase")
        check("pipeline-limit", "SIXTEEN")
        command("clear")
        command("dyncheck")
        command("supervise /bin/echo supervised")
        check("processes","dynamic linking ok","supervised")
        command("clear")
        command("cat")
        command("live tty")
        text=rows(snap("live"))
        print(text,flush=True)
        assert text.count("live tty")==2
        keys("ctrl+d")
        command("clear")
        command("cat | uppercase")
        command("hello from stdin")
        check("interactive","HELLO FROM STDIN")
        keys("ctrl+d")
        command("clear")
        command("cat")
        keys("ctrl+c")
        command("status")
        check("blocked-interrupt", "130")
        command("clear")
        command("cd /data")
        command("ls")
        command("./say.elf 'hello kui' | uppercase")
        command("cat server.log | words")
        command("lines < metrics.csv > /tmp/count")
        command("cat /tmp/count")
        check("files","HELLO KUI","144","13")
        command("clear")
        command("echo 'one two'|cat|uppercase|words")
        keys("up","ret")
        command("sleep 60 &")
        command("jobs")
        command("ps")
        text=rows(snap("jobs"))
        print("\n".join(text),flush=True)
        assert any("tty" in s and "3     /bin/sh" in s for s in text)
        assert text.count("2")==2 and any("sleeping" in s and "sleep" in s for s in text)
        pid=next(re.match(r"\[(\d+)\] started",s)[1] for s in text if s.endswith("] started"))
        command("fg "+pid)
        keys("ctrl+c")
        command("status")
        command("jobs")
        check("interrupt","130","No active jobs")
        command("echo bad > server.log")
        command("cat server.log | lines")
        check("readonly","Output must be in /home or /tmp","18")
        keys("ctrl+d")
        time.sleep(.5)
        keys("f3")
        command("pwd")
        check("reopen", "/")
    assert image.read_bytes()==original
    print("Terminal QEMU checks passed")
