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
codes = {" ": "spc", "/": "slash", ".": "dot", "|": "shift+backslash",
         ">": "shift+dot", "<": "shift+comma", "&": "shift+7", "'": "apostrophe"}

# Match grayscale terminal cells by their ink masks. The threshold varies
# slightly across prompt, stdout and stderr colors.
atlas = Path("assets/fonts/terminal/regular.atlas").read_bytes()

def mask(data, cutoff):
    return int.from_bytes(bytes(1 if v > cutoff else 0 for v in data), "big")

chars = {mask(atlas[i:i+128], cutoff): chr(32+i//128)
         for i in range(0, len(atlas), 128) for cutoff in range(70, 126, 5)}

def rows(image):
    pixels = subprocess.check_output(["magick", str(image), "-crop", "304x342+317+171",
                                      "+repage", "-depth", "8", "gray:-"])
    def cell(x, y):
        data = b"".join(pixels[i:i+8] for i in range(y*304+x, (y+16)*304+x, 304))
        bits = mask(data, 90)
        best = min(chars, key=lambda m: (m ^ bits).bit_count())
        return chars[best] if (best ^ bits).bit_count() <= 3 else "?"
    return ["".join(cell(x,y) for x in range(0,304,8)).rstrip() for y in range(0,342,18)]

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
        check("readonly","Output must be in /tmp (RAM)","18")
        keys("ctrl+d")
        time.sleep(.5)
        keys("f3")
        command("pwd")
        check("reopen", "/")
    assert image.read_bytes()==original
    print("Terminal QEMU checks passed")
