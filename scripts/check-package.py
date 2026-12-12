"""Exercise a signed local repository in a guest on an isolated test server."""
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import runpy
import subprocess
import tempfile
import threading
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/package").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ".": "dot", ":": "shift+semicolon"}


def command(line):
    keys(*(codes.get(c, c) for c in line), "ret")
    time.sleep(.45)


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        data = assets.get(self.path[1:])
        if data is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


with tempfile.TemporaryDirectory() as folder, HTTPServer(("127.0.0.1",0), Fixture) as server:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    subprocess.run(["bash","scripts/kui-cc.sh","userspace/hello.c","-o",temp/"demo"], check=True)
    app = (temp / "demo").read_bytes()
    digest = hashlib.sha256(app).hexdigest()
    index = f"example {digest} support\nsupport {digest}\n".encode()
    # Disposable test signer. Only the public point and signature are served.
    signer = temp / "signer.pem"
    subprocess.run(["openssl","ecparam","-name","prime256v1","-genkey","-noout","-out",signer],check=True)
    point = subprocess.check_output(["openssl","pkey","-in",signer,"-pubout","-outform","DER"])[-65:]
    signature = subprocess.check_output(["openssl","dgst","-sha256","-sign",signer],input=index)
    signer.unlink()
    assets = {"example":app, "support":app, "index":index, "pub":point,
              "sig":signature, "bad":index+b"\n"}
    threading.Thread(target=server.serve_forever,daemon=True).start()
    net = ("-netdev","user,id=nic","-device","virtio-net-pci,netdev=nic,disable-legacy=on")
    with boot(temp,"catalog",devices=net,delay=.085,captures=out) as (keys,snap):
        keys("f3")
        time.sleep(.5)
        command("login")
        command("cd /home")
        for name in assets:
            command(f"wget http://10.0.2.2:{server.server_port}/{name}")
        command("pkg signed bad sig pub example")
        lines = rows(snap("rejected"))
        assert "pkg: Bad message" in lines, lines
        command("pkg signed index sig pub example")
        command("pkg list")
        lines = rows(snap("installed"))
        assert "example" in lines and "support" in lines, lines
        command("example")
        assert "Hello from kui" in rows(snap("ran"))
    server.shutdown()
    print("Signed catalog, changed catalog rejection and dependency installation passed")
