"""Exercise the pinned native CPython interpreter through Terminal in QEMU."""
from pathlib import Path
import json
import runpy
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/python").resolve()
out.mkdir(exist_ok=True)

codes = {
    " ": "spc", "/": "slash", ".": "dot", "-": "minus", "_": "shift+minus",
    "=": "equal", "+": "shift+equal", "|": "shift+backslash", ">": "shift+dot",
    "<": "shift+comma", "?": "shift+slash", "&": "shift+7", "'": "apostrophe",
    '"': "shift+apostrophe", "(": "shift+9", ")": "shift+0", "*": "shift+8",
    ":": "shift+semicolon", ";": "semicolon", ",": "comma", "$": "shift+4",
    "[": "bracket_left", "]": "bracket_right", "{": "shift+bracket_left",
    "}": "shift+bracket_right", "\\": "backslash", "!": "shift+1",
}

def qcode(c):
    if c.isalpha() and c.isupper():
        return "shift+" + c.lower()
    return codes.get(c, c)


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    subprocess.run([sys.executable, "scripts/make-home.py", str(disk)], check=True)
    probe = socket.socket()
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]
    probe.close()
    devices = (
        "-netdev", f"user,id=nic,hostfwd=tcp:127.0.0.1:{port}-:8000",
        "-device", "virtio-net-pci,netdev=nic,disable-legacy=on",
        "-drive", f"file={disk},format=raw,if=none,id=home",
        "-device", "virtio-blk-pci,drive=home",
    )
    evidence = {"http_port": port, "checks": []}
    with boot(temp, "python", devices=devices, delay=.08, captures=out) as (keys, snap):
        def type_text(text):
            keys(*(qcode(c) for c in text))

        def command(text, pause=.28):
            type_text(text)
            keys("ret")
            time.sleep(pause)

        def line(text):
            type_text(text)
            keys("ret")
            time.sleep(.08)

        def text(label):
            return rows(snap(label))

        def check(label, *expected, timeout=8):
            deadline = time.monotonic() + timeout
            lines = []
            while True:
                lines = text(label)
                missing = [value for value in expected
                           if not any(value in line for line in lines)]
                if not missing:
                    print("\n".join(lines), flush=True)
                    evidence["checks"].append(label)
                    return
                if time.monotonic() >= deadline:
                    print("\n".join(lines), flush=True)
                    raise AssertionError((label, missing, lines))
                time.sleep(.5)

        keys("f3")
        time.sleep(.55)
        command("login")
        command('python3 -c "import sys;print(sys.version)"', .5)
        check("version", "3.11.18")
        command('python3 -c "import sys,os,io,json,re,math,time,pathlib;print(\'imports-\'+\'ok\')"', .5)
        command("echo py-status:$?")
        check("imports", "imports-ok", "py-status:0")

        command("cat > /home/demo.py")
        line("import json,os,pathlib,re,math,time")
        line("assert math.sqrt(9)==3")
        line("assert re.fullmatch('py.*','python')")
        line("assert time.time()>=0")
        line("try:")
        line("    1/0")
        line("except ZeroDivisionError:")
        line("    x=7")
        line("p=pathlib.Path('/home/pydata.txt')")
        line("p.write_text(json.dumps(dict(n=x)))")
        line("os.sync()")
        line("print('script-'+'ok')")
        keys("ctrl+d")
        time.sleep(.35)
        command("python3 /home/demo.py", .5)
        check("script", "script-ok")
        command('python3 -c "import json;print(\'file-\'+\'ok\' if json.load(open(\'/home/pydata.txt\')).get(\'n\')==7 else \'bad\')"', .5)
        check("file-io", "file-ok")

        command("python3 /usr/src/python-matrix.py", 3.5)
        check("matrix", "matrix-ok", timeout=12)

        command('python3 -c "import subprocess;p=subprocess.run((\'/bin/echo\',\'pipe-\'+\'ok\'),stdout=-1);print(p.returncode);print(p.stdout.decode().strip())"', 3.8)
        command("echo py-status:$?")
        check("subprocess", "pipe-ok", "py-status:0")

        command("python3", .5)
        check("repl-prompt", ">>>", timeout=12)
        line("print('repl-'+'ok')")
        time.sleep(.6)
        check("repl", "repl-ok")
        line("exit()")
        time.sleep(.7)

        command("cd /home")
        command("python3 -m http.server -b 0.0.0.0 8000 &", 2.0)
        check("http-ready", "Serving HTTP", timeout=10)
        def fetch(path):
            deadline = time.monotonic() + 18
            error = None
            while time.monotonic() < deadline:
                try:
                    with urllib.request.urlopen(f"http://127.0.0.1:{port}/{path}", timeout=3) as reply:
                        return reply.status, reply.read()
                except Exception as exc:
                    error = repr(exc)
                    time.sleep(.45)
            raise AssertionError((path, error))

        response = fetch("pydata.txt")
        assert response[0] == 200 and response[1] == b'{"n": 7}', response
        matrix_response = fetch("matrix.txt")
        assert matrix_response[0] == 200, matrix_response
        matrix_text = matrix_response[1].decode()
        matrix_status = dict(line.split(':', 1) for line in matrix_text.splitlines() if ':' in line)
        (out / "stdlib-matrix.txt").write_text(matrix_text)
        required = [
            'sys', 'os', 'io', 'json', 're', 'math', 'time', 'pathlib',
            'zlib', 'gzip', 'zipfile', 'tarfile', 'hashlib', 'pickle',
            'threading', 'queue', 'subprocess', 'selectors', 'select', 'socket',
            'decimal', 'fractions', 'statistics', 'xml.etree.ElementTree',
            'plistlib', 'zoneinfo', 'sysconfig', 'unicodedata',
        ]
        missing = [f'{name}:{matrix_status.get(name, "missing")}' for name in required
                   if matrix_status.get(name) != 'ok']
        assert not missing, missing
        for feature in ('compression', 'hashes', 'data-formats', 'numeric', 'threads',
                        'subprocess', 'unix-socketpair', 'signals', 'asyncio-poll-selector', 'clocks', 'poll', 'select', 'mmap', 'filesystem', 'configuration'):
            assert matrix_status.get('use-' + feature) == 'ok', (feature, matrix_status.get('use-' + feature))
        evidence["stdlib"] = matrix_status
        evidence["http"] = {"status": response[0], "body": response[1].decode()}
        (out / "http-response.txt").write_bytes(response[1] + b"\n")
        lines = text("http-server")
        print("\n".join(lines), flush=True)
        evidence["checks"].append("http-server")
        command("fg")
        time.sleep(.4)
        keys("ctrl+c")
        time.sleep(.5)
        lines = text("shutdown")
        print("\n".join(lines), flush=True)
        serial = (out / "python.log").read_text(errors="replace")
        assert "[net] virtio-net online" in serial, serial[-3000:]
        assert "[block] home=" in serial and "[home] RAM only" not in serial, serial[-3000:]
        evidence["serial_tail"] = serial[-2000:]
    saved = temp / "saved"
    recovery = subprocess.run(
        [sys.executable, "scripts/recover-home.py", str(disk), "--extract", saved],
        check=True, capture_output=True, text=True)
    assert (saved / "pydata.txt").read_bytes() == b'{"n": 7}'
    assert (saved / "matrix.txt").read_text() == matrix_text
    selected = [line for line in recovery.stdout.splitlines()
                if line.startswith("Selected generation ")]
    assert len(selected) == 1, recovery.stdout
    generation = int(selected[0].rsplit(" ", 1)[1])
    assert generation > 0, recovery.stdout
    evidence["persistent_home"] = {
        "generation": generation,
        "files": ["pydata.txt", "matrix.txt"],
    }
    (out / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print("Python QEMU checks passed")
