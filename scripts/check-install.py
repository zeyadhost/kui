"""Install an independent musl application from a disposable HTTP endpoint."""
from pathlib import Path
import hashlib
import runpy
import socket
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/install").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", ":": "shift+semicolon",
         "|": "shift+backslash", ">": "shift+dot", "&": "shift+7", "'": "apostrophe"}


def command(line):
    keys(*(codes.get(c, c) for c in line), "ret")
    time.sleep(.35)


def check(name, expected):
    deadline = time.monotonic() + 8
    while True:
        text = rows(snap(name))
        if expected in text:
            print(expected, flush=True)
            return
        if time.monotonic() >= deadline:
            raise AssertionError((expected, text))


with tempfile.TemporaryDirectory() as tmp, socket.socket() as tcp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    subprocess.run(["python3", "scripts/make-home.py", disk], check=True)
    source = temp / "example.c"
    source.write_text('#include <stdio.h>\nint main(void) { puts("Independent program ran"); }\n')
    subprocess.run(["bash", "scripts/kui-cc.sh", source, "-o", temp / "example"], check=True)
    app = (temp / "example").read_bytes()
    digest = hashlib.sha256(app).hexdigest()
    tcp.bind(("127.0.0.1", 0))
    tcp.listen(1)
    tcp.settimeout(5)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home", "-device", "virtio-blk-pci,drive=home")
    net = ("-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
    with boot(temp, "install", devices=devices + net, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.45)
        command("login")
        command("cd /home")
        command("echo 'hello from kui' > hello.txt")
        command("cat hello.txt | grep hello")
        check("pipe", "hello from kui")
        command("cp /usr/src/hello.c hello.c")
        command("tcc -static -o demo hello.c")
        time.sleep(.6)
        command("./demo")
        check("compiler", "Hello from kui")
        command(f"wget http://10.0.2.2:{tcp.getsockname()[1]}/example")
        try:
            peer, _ = tcp.accept()
        except TimeoutError:
            print(rows(snap("connect-error")))
            raise
        with peer:
            peer.settimeout(5)
            request = b""
            while b"\r\n\r\n" not in request:
                data = peer.recv(4096)
                assert data and len(request) < 8192, request
                request += data
            assert request.startswith(b"GET /example HTTP/1."), request
            peer.sendall(f"HTTP/1.0 200 OK\r\nContent-Length: {len(app)}\r\n\r\n".encode() + app)
        time.sleep(1)
        check("download", "'example' saved")
        command(f"echo '{digest}  example' | sha256sum -c - && pkg install example hello")
        command("hello")
        check("installed", "Independent program ran")
    with boot(temp, "offline", devices=devices, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.45)
        command("hello")
        check("offline", "Independent program ran")
    print("Verified download, installation and offline execution passed")
