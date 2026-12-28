"""Exercise the expanded Unix command set in the real Terminal under QEMU."""
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/unix").resolve()
out.mkdir(exist_ok=True)

codes = {
    "$": "shift+4", "?": "shift+slash", "-": "minus", " ": "spc",
    "/": "slash", ".": "dot", "|": "shift+backslash", ">": "shift+dot",
    "<": "shift+comma", "&": "shift+7", "'": "apostrophe", '"': "shift+apostrophe",
    "=": "equal", ";": "semicolon", ":": "shift+semicolon", "*": "shift+8",
    "_": "shift+minus", ",": "comma", "\\": "backslash",
}

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    image = temp / "data.iso"
    subprocess.run([sys.executable, "scripts/make-data.py", str(image)], check=True)
    original = image.read_bytes()
    with boot(temp, "unix", image, delay=.085, captures=out) as (keys, snap):
        def command(s, wait=.28):
            def keycode(c):
                if c.isupper():
                    return "shift+" + c.lower()
                return codes.get(c, c)
            keys(*(keycode(c) for c in s), "ret")
            time.sleep(wait)

        def check(label, *patterns):
            text = rows(snap(label))
            print("\n".join(text), flush=True)
            for pattern in patterns:
                assert any(re.search(pattern, line) for line in text), (label, pattern, text)
            return text

        keys("f3")
        time.sleep(.4)

        command("clear")
        command("realpath /tmp/../data/./server.log")
        command("which uppercase")
        command("hostname")
        command("df /home /tmp")
        command("free")
        command("uptime")
        check(
            "system",
            r"^/data/server\.log$",
            r"^/bin/uppercase$",
            r"^localhost$",
            r"^kui-home\s+2048\s+",
            r"^kui-tmp\s+2048\s+",
            r"^Mem:\s+",
            r"^Swap:\s+",
            r"^up 0:\d\d, [1-9]\d* processes$",
        )

        command("clear")
        command("df -h /tmp")
        command("free -h")
        check(
            "human",
            # The desktop starts X0. Its directory and socket consume two
            # 48-byte filesystem records plus 14 and 17 bytes of path names.
            r"^kui-tmp\s+2M\s+127B\s+2M /tmp$",
            r"^Mem:\s+\d+M",
            r"^Swap:\s+0B",
        )

        command("clear")
        command("printf abc | base64")
        command("printf 'abc\\n' | base64 | base64 -d | uppercase")
        command("printf abc | sha1sum | fold -w 32")
        command("printf abc | md5sum")
        command("printf abc | cksum")
        check(
            "encoding",
            r"^YWJj$",
            r"^ABC$",
            r"^a9993e364706816aba3e25717850c26c$",
            r"^9cd0d89d\s+-$",
            r"^900150983cd24fb0d6963f7d28e17f72\s+-$",
            r"^1219131554 3$",
        )

        command("clear")
        command("printf 'x\\ny\\n' | nl")
        command("printf abcdef | fold -w 3")
        command("printf A | od -An -tx1")
        command("seq 4")
        check(
            "text",
            r"^\s+1\s+x$",
            r"^\s+2\s+y$",
            r"^abc$",
            r"^def$",
            r"^\s+41$",
            r"^1$",
            r"^2$",
            r"^3$",
            r"^4$",
        )

        command("clear")
        command("printf '\\ta\\n' | expand | od -An -tx1", wait=.35)
        command("printf '\\ta\\n' | expand | unexpand | od -An -tx1", wait=.35)
        command("strings /bin/busybox | grep usyBo | head -1", wait=.4)
        check(
            "tabs-strings",
            r"20 20 20 20 20 20 20 20 61 0a",
            r"09 61 0a",
            r"BusyBox",
        )

        command("clear")
        command("printf abc | dd bs=1 count=2")
        command("seq 40 > /tmp/long")
        command("du -b /tmp/long")
        command("mktemp /tmp/mt.XXXXXX")
        command("df /tmp/long")
        check(
            "files",
            r"^ab2\+0 records in$",
            r"^2\+0 records out$",
            r"^111\s+/tmp/long$",
            r"^/tmp/mt\.[A-Za-z0-9]{6}$",
            r"^kui-tmp\s+2048\s+1\s+\d+\s+/tmp$",
        )

        command("clear")
        command("timeout 2 echo ok", wait=.45)
        command("timeout 1 sleep 5", wait=1.45)
        command("status")
        check("timeout", r"^ok$", r"^124$")

        command("clear")
        command("more /tmp/long", wait=.45)
        check("more", r"More")
        keys("q")
        time.sleep(.35)
        command("echo pager-done")
        command("status")
        check("more-done", r"^pager-done$", r"^0$")

        command("clear")
        command("seq 40 | more", wait=.45)
        keys("r")
        time.sleep(.35)
        command("echo rest-done")
        command("status")
        check("more-rest", r"^40$", r"^rest-done$", r"^0$")

        command("clear")
        command("more /tmp/long | tail -1", wait=.35)
        command("status")
        check("more-pipe", r"^40$", r"^0$")

        command("clear")
        command("help", wait=.4)
        check("help", r"more FILE", r"df \[-hkmb\]", r"expand/unexpand")

        command("clear")
        command("df /")
        command("status")
        command("df -x")
        command("status")
        check(
            "usage-error",
            r"df: /: no free-space accounting",
            r"df: unsupported option '-x'",
            r"^1$",
            r"^2$",
        )

        keys("ctrl+d")
        time.sleep(.3)
    assert image.read_bytes() == original
    print("Unix command QEMU checks passed")
