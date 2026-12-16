"""Guest pairing with disposable credentials only. --live uses the deployed relay."""
import base64
from hashlib import sha256
from email.utils import formatdate
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import shutil
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import zlib

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

live = "--live" in sys.argv
desktop_wifi = "--desktop-wifi" in sys.argv
if live and desktop_wifi:
    raise SystemExit("The desktop Wi-Fi fixture is offline only")
boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
secret = secrets.token_hex(24).encode()
fingerprint = sha256(secret).hexdigest()[:8]
alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def code_for(pub):
    n = int.from_bytes(sha256(pub).digest()[:5], "big")
    return "".join(alphabet[(n >> shift) & 31] for shift in range(35, -1, -5))


def phone(code, encoded):
    pub = base64.urlsafe_b64decode(encoded + "=")
    assert code_for(pub) == code
    eph = X25519PrivateKey.generate()
    shared = eph.exchange(X25519PublicKey.from_public_bytes(pub))
    key = HKDF(algorithm=hashes.SHA256(), length=32, salt=sha256(code.encode()).digest(),
               info=b"kui-openui-key-v1").derive(shared)
    iv = os.urandom(12)
    ct = AESGCM(key).encrypt(iv, secret, code.encode())
    return dict(eph=encode(eph.public_key().public_bytes_raw()), nonce=encode(iv), ct=encode(ct))


def relay(action, status, **params):
    url = "https://kernelui.pages.dev/api/pair/" + action
    context = ssl.create_default_context()
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    body = json.dumps(params).encode() if params else None
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json", "User-Agent": "kui-gateway-check/1"})
    try:
        response = urllib.request.urlopen(req, context=context, timeout=15)
    except urllib.error.HTTPError as e:
        response = e
    with response:
        assert response.status == status, (action.split("?")[0], response.status)
        return json.load(response) if status == 200 else None


def live_vector():
    # The website's RFC 7748 test message, never a Gateway credential.
    pub = "hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"
    code = "6069S5G3"
    exp = int(time.time()) + 120
    blob = dict(eph="3p7bfXt9wbTTW2HC7OQ1Nz-DQ8hbeGdNrfx-FG-IK08",
                nonce="AAECAwQFBgcICQoL", ct="GTvDGDaa6UKLHF2lgIgCJ3vGtBzcK5dDG04P6nqPj9WnxQ")
    relay("publish", 400, code=code, pub=pub, exp=exp+700)
    relay("publish", 400, code="00000000", pub=pub, exp=exp)
    session = dict(code=code, pub=pub, exp=exp)
    token = relay("publish", 200, **session)["token"]
    owner = dict(code=code, token=token)
    try:
        relay("publish", 409, **session)
        relay("fetch", 404, code=code, token=encode(os.urandom(32)))
        relay("fetch", 204, **owner)
        relay("seal", 400, code=code, **dict(blob, nonce="a"))
        relay("seal", 204, code=code, **blob)
        relay("seal", 409, code=code, **blob)
        assert relay("fetch", 200, **owner) == blob
        relay("fetch", 404, **owner)
    except Exception:
        try:
            relay("cancel", 204, **owner)
        finally:
            raise
    print("Relay vector, expiry bound, code mismatch, duplicates, wrong token, waiting, nonce and replay passed")


def type_line(text):
    codes = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", '"': "shift+apostrophe"}
    keys(*(codes.get(c, c) for c in text), "ret")


def wait_for(pattern, label, timeout=45):
    until = time.monotonic()+timeout
    while time.monotonic() < until:
        text = "\n".join(rows(snap(label)))
        if secret.decode() in text:
            raise AssertionError("unexpected credential on screen")
        match = re.search(pattern, text)
        if match:
            return match
        if "Pair failed" in text or "unavailable" in text:
            break
        time.sleep(.5)
    raise AssertionError(label + " did not reach expected state")


def setup_menu():
    keys("meta_l", *(["down"] * 7), "ret")
    time.sleep(.6)


def advance_utc_during_pairing():
    # Start > Apps > System > Clock. A local RTC at UTC-01:00 moves
    # guest UTC forward an hour, well beyond the five-minute expiry.
    keys("meta_l", "down", "ret", "up", "up", "ret")
    keys("tab", "left", "tab", "ret", "tab", "tab", "tab", "tab", "ret")
    read_clock = runpy.run_path("scripts/check-clock.py")["clock_rows"]
    raw, desktop, utc = read_clock(snap("pair-clock-step"))
    assert raw == desktop != utc, "Failed to advance guest UTC while pairing"
    setup_menu()  # Return to the same pending session.


def guest_pair():
    if not live:
        setup_menu()
        # The fixture holds each fetch until its preceding state is on screen.
        # Sample the code and retry rows of the Compact dialog at 1280x720.
        for state in ("pending", "retry", "recovered"):
            assert polling.wait(35), "Missing fetch during " + state
            polling.clear()
            try:
                path = snap("setup-" + state)
                def row(y, width):
                    return subprocess.check_output([shutil.which("magick") or "convert", path,
                        "-crop", f"{width}x18+389+{y}", "-depth", "8", "gray:-"])
                # The tip of the software pointer reaches y=378 at x=640.
                code, diagnostic = row(294, 490), row(378, 220)
                if state == "pending":
                    original = code
                    assert min(original) < 100
                assert code == original, "Pairing code changed during " + state
                assert (min(diagnostic) < 100) == (state == "retry"), state
                if state == "retry":
                    advance_utc_during_pairing()
            finally:
                resume.set()
        print("Pairing code stayed visible through a failed fetch and recovery")
        assert sent.wait(35), "Start did not pair"
        time.sleep(1)
        snap("setup-paired")
        keys("f3")
        time.sleep(.5)
        type_line("gateway status")
        wait_for("Gateway key "+fingerprint+r" \(persistent\)", "paired")
        return
    keys("f3")
    time.sleep(.5)
    type_line("gateway pair")
    m = wait_for(r"kernelui.pages.dev/pair  (\w{4})-(\w{4})", "pair")
    code = "".join(m.groups())
    pub = relay("lookup?code="+code, 200)["pub"]
    relay("seal", 204, code=code, **phone(code, pub))
    wait_for("Gateway key "+fingerprint, "paired")
    relay("lookup?code="+code, 404)
    print("Guest paired and authenticated the test fingerprint")


def guest_check():
    keys("f3")
    time.sleep(.5)
    type_line("gateway key")
    wait_for("\n"+fingerprint+"\n", "reboot")
    print("Guest retrieved fingerprint after reboot")
    if not live:
        test_ask()
        setup_menu()
        keys("tab", "ret")
        time.sleep(.6)
        keys("f3")
        time.sleep(.45)
    else:
        type_line("gateway forget")
        wait_for("Key forgotten", "forget")
    type_line("gateway status")
    wait_for("No key. Demo mode", "empty")


def openssl(*args):
    subprocess.run(["openssl", *args], cwd=temp, check=True, stderr=subprocess.PIPE)


def install_desktop_fixture(root):
    # Stand in only for the physical device and its already verified ACK.
    # Use the production handoff, NIC registration, guest stack and vault.
    kernel = temp/"kernel"
    shutil.copytree("kernel", kernel, ignore=shutil.ignore_patterns("target"))
    for name in ("assets", "openui-core", "userspace", "build"):
        (temp/name).symlink_to(Path(name).resolve())
    with (kernel/"Cargo.toml").open("a") as f:
        f.write("\n[workspace]\n")
    path = kernel/"src/drivers/iwl8260/mod.rs"
    marker = 'output("wifi: 8086:24f3 absent, skipped", None);'
    source = path.read_text()
    assert source.count(marker) == 1
    path.write_text(source.replace(marker, """
        use crate::drivers::virtio_net as nic;
        if crate::wifi_desktop() {
            if let Some(mac) = nic::init(devices) {
                struct TestRadio(Timer);
                impl desktop::Device for TestRadio {
                    fn send(&mut self, f: &[u8]) -> Result<()> {
                        // The physical radio waits for completion. The fixture's
                        // virtio ring can temporarily run out of free descriptors.
                        self.0.poll(100_000, "fixture TX timeout", || Ok(nic::send_frame(f)))
                    }
                    fn recv(&mut self, f: &mut [u8]) -> Result<usize> {
                        if !nic::link_up() { return Err("fixture disconnected"); }
                        Ok(nic::recv_frame(f).unwrap_or(0))
                    }
                    fn stop(&mut self) -> core::result::Result<(), StopError> { Ok(()) }
                }
                let lease = ipv4::DhcpMessage {
                    xid: 1, msg_type: 5, lease_seconds: Some(3600), subnet_supplied: true, yiaddr: [10,0,2,15],
                    subnet_mask: [255,255,255,0], server_id: [10,0,2,2],
                    router: [10,0,2,2], dns: [10,0,2,2],
                };
                desktop::attach(mac, lease, alloc::boxed::Box::new(TestRadio(Timer::new().unwrap())));
            }
        }
    """))
    subprocess.run(["cargo", "build", "--release", "--locked", "--features", "lab-https"],
                   cwd=kernel, check=True, env=dict(os.environ, KUI_BUILD_SHA="0"*40))
    shutil.copyfile(kernel/"target/x86_64-unknown-none/release/kui-kernel", root/"boot/kui-kernel")
    cfg = root/"boot/limine/limine.conf"
    cfg.write_text(cfg.read_text().replace("    protocol: limine",
        "    protocol: limine\n    cmdline: intel-wifi=desktop wifi-wpa2=prompt", 1))


def provision_tls():
    openssl("req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            "-keyout", "root.key", "-out", "ca.pem", "-subj", "/CN=Test root",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("x509", "-in", "ca.pem", "-outform", "der", "-out", "ca.der")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
            "-out", "server.csr", "-subj", "/CN=ok.test")
    (temp/"ext").write_text("subjectAltName=DNS:ok.test\nbasicConstraints=CA:FALSE\n")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "root.key",
            "-CAcreateserial", "-days", "1", "-out", "server.pem", "-extfile", "ext")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(temp/"server.pem", temp/"server.key")
    # Provision a local trust anchor on the home disk. The guest disallows
    # networking in jobs with a /data grant.
    ca = (temp/"ca.der").read_bytes()
    path = b"/home/ca.der"
    payload = struct.pack("<5I", 0o100644, 1000, 1000, len(path), len(ca)) + path + ca
    header = struct.pack("<8sQI", b"KUIHOME1", 1, len(payload))
    with disk.open("r+b") as f:
        f.seek(disk.stat().st_size//2)
        f.write((header+struct.pack("<I", zlib.crc32(header+payload))).ljust(512,b"\0")+payload)
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    tcp = socket.socket()
    udp = socket.socket(type=socket.SOCK_DGRAM)
    for s in (tcp, udp):
        s.bind(("127.0.0.1", 0))
        s.settimeout(80)
    tcp.listen(4)

    # Only the temporary ISO trusts this CA. Never replace build/kui.iso.
    root = temp/"iso_root"
    shutil.copytree("build/iso_root", root)
    if desktop_wifi:
        install_desktop_fixture(root)
    subprocess.run(["build/tools/sdk/bin/musl-gcc", "-Os", "-march=x86-64", "-mno-avx", "-static",
                    "-fno-pie", "-no-pie", "-Wl,-z,separate-code", "-Ibuild/tools/bearssl-0.6/inc", "-Ibuild",
                    f"-DGATEWAY_FIXTURE={tcp.getsockname()[1]}", f'-DFIXTURE_DNS="10.0.2.2:{udp.getsockname()[1]}"',
                    "-o", root/"boot/gateway.elf", "userspace/gateway.c",
                    "build/tools/bearssl-0.6/build/libbearssl.a"], check=True)
    subprocess.run([sys.executable, "scripts/pack-bin.py", root/"boot"], check=True)
    subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J", "-b", "boot/limine/limine-bios-cd.bin",
                    "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", root, "-o", image],
                   check=True, stderr=subprocess.PIPE)

    def serve():
        token = encode(os.urandom(32))
        errors = [] if desktop_wifi else ["date", "dns", "tls", "skew", "publish", "cancel"]
        for action in errors + ["publish", "fetch", "fetch", "fetch", "dns", "ask", "desktop"]:
            query, address = udp.recvfrom(1024)
            assert query[12:] == b"\x02ok\x04test\x00\x00\x01\x00\x01"
            if action == "dns":
                udp.sendto(query[:2]+bytes.fromhex("81830001000000000000")+query[12:], address)
                continue
            udp.sendto(query[:2]+bytes.fromhex("81800001000100000000")+query[12:] +
                       bytes.fromhex("c00c000100010000003c00040a000202"), address)
            conn, _ = tcp.accept()
            conn.settimeout(15)
            if action == "date":
                with conn:
                    try:
                        with context.wrap_socket(conn, server_side=True):
                            raise AssertionError("Guest trusted a future certificate")
                    except (ssl.SSLError, ConnectionError):
                        pass
                continue
            if action == "tls":
                with conn:
                    conn.recv(4096)
                    conn.sendall(bytes.fromhex("15030300020228"))  # fatal handshake_failure
                continue
            with conn, context.wrap_socket(conn, server_side=True) as channel:
                req = channel.makefile("rb")
                path = req.readline().split()[1]
                headers = {}
                while (line := req.readline()) != b"\r\n":
                    name, value = line.split(b":", 1)
                    headers[name.lower()] = value.strip()
                assert headers[b"content-type"] == b"application/json"
                data = json.loads(req.read(int(headers[b"content-length"])))
                if action == "skew":
                    assert path == b"/api/pair/publish"
                    date = formatdate(time.time()+7200, usegmt=True).encode()
                    channel.sendall(b"HTTP/1.1 400 Bad Request\r\nDate: "+date+b"\r\nContent-Length: 0\r\n\r\n")
                    req.close()
                    continue
                if action in ("ask", "desktop"):
                    assert path == b"/v1/chat/completions"
                    if not secrets.compare_digest(headers[b"authorization"], b"Bearer " + secret):
                        raise AssertionError("incorrect bearer")
                    assert data["stream"] and "OpenUI Lang" in data["messages"][0]["content"]
                    assert data["messages"][1]["content"].endswith("User request: test window")
                    channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                    stream = b": comment\r\n\r\n"
                    for chunk in ['root = Window("Sta', 'tus", 440, 280, [ok, warn])\n',
                                  'ok = Callout("success", "Saved", "Stored on disk.")\n',
                                  'warn = Callout("warning", "Low space", "Remove a saved tool.")']:
                        if action == "desktop":
                            chunk = chunk.replace('"warning"', '"error"')
                        delta = {"choices":[{"delta":{"content":chunk}}]}
                        stream += b"data: "+json.dumps(delta).encode()+b"\r\n\r\n"
                    stream += b"data: [DONE]\n\n"
                    for offset in range(0,len(stream),13):
                        chunk = stream[offset:offset+13]
                        channel.sendall(b"%x\r\n"%len(chunk)+chunk+b"\r\n")
                    channel.sendall(b"0\r\n\r\n")
                    req.close()
                    continue
                assert b"authorization" not in headers and path == ("/api/pair/"+action).encode()
                if action == "publish":
                    assert 0 < data["exp"]-time.time() <= 600
                    code = data["code"]
                    blob = phone(code, data["pub"])
                    result = {"token":token}
                    fetches = 0
                else:
                    assert data == {"token":token, "code":code}
                    if action == "cancel":
                        channel.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
                        req.close()
                        cancelled.set()
                        continue
                    polling.set()
                    assert resume.wait(10), "Gateway setup capture stalled"
                    resume.clear()
                    fetches += 1
                    if fetches < 3:
                        if fetches == 1:
                            # Truncated HTTPS response. Keep the session alive.
                            channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{")
                        else:
                            channel.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
                        req.close()
                        continue
                    result = blob
                body = json.dumps(result).encode()
                channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n"%len(body) + body)
                req.close()
            if action == "publish":
                published.set()
            if action == "fetch":
                sent.set()
            print("Fixture", action, flush=True)
        tcp.close()
        udp.close()
        served.set()

    threading.Thread(target=serve, daemon=True).start()


published = threading.Event()
cancelled = threading.Event()
polling = threading.Event()
resume = threading.Event()
sent = threading.Event()
served = threading.Event()


def test_ask():
    type_line('gateway ask "test window"')
    wait_for("gateway: DNS failed", "ask-dns", timeout=20)
    for cmd in ("terminal", "desktop"):
        if cmd == "terminal":
            type_line('gateway ask "test window"')
        else:
            keys("meta_l","ret")
            time.sleep(.5)
            type_line("test window")
        until = time.monotonic()+24
        while time.monotonic() < until:
            path = snap(cmd)
            pixels = subprocess.check_output([shutil.which("magick") or "convert", str(path), "-depth", "8", "rgb:-"])
            # Same rendered semantic bars as check-generated.py. Auto-placement
            # changes the origin between terminal and native Run submissions.
            def bars(colour):
                rgb = bytes.fromhex(colour)*3
                return sum(pixels[i:i+9] == rgb and pixels[i+3840*32:i+3840*32+9] == rgb
                           for i in (m.start() for m in re.finditer(re.escape(rgb), pixels)))
            if bars("236542") and bars("875100" if cmd == "terminal" else "A03535"):
                break
            time.sleep(.5)
        else:
            raise AssertionError("Missing rendered callouts in " + cmd)
    assert served.wait(3)
    print("Authenticated TLS 1.2 POST and evaluated SSE from Terminal and Run")


def expect_pair_error(expected, label):
    type_line("gateway pair")
    wait_for(expected, label, timeout=20)
    print("Pairing diagnostic:", expected, flush=True)


def pairing_errors():
    global keys, snap
    # A real misdated RTC must fail certificate verification. All other
    # errors use a current clock and a different failure at each layer.
    with boot(temp, "old", boot_iso=image, devices=devices+("-rtc", "base=2020-01-01"), delay=.085,
              captures=temp) as (keys, snap):
        keys("f3")
        time.sleep(.5)
        expect_pair_error("TLS date mismatch", "date")
    with boot(temp, "errors", boot_iso=image, devices=devices, delay=.085, captures=temp,
              controls=True) as (keys, snap, rpc):
        keys("f3")
        time.sleep(.5)
        rpc("set_link", name="nic", up=False)
        expect_pair_error("virtio-net: No Ethernet link", "down")
        rpc("set_link", name="nic", up=True)
        expect_pair_error("DNS failed", "dns")
        expect_pair_error("TLS failed", "tls")
        expect_pair_error("Clock skew", "skew")
        setup_menu()
        assert published.wait(15), "Missing publish before cancellation"
        keys("tab", "ret")  # Close is the only enabled control while pairing.
        assert cancelled.wait(15), "Closing Gateway setup did not cancel the pending session"
        print("Relay received cancellation for the published code")
    isolated = devices[:4]+("-netdev", "hubport,id=nic,hubid=0", *devices[-2:])
    with boot(temp, "isolated", boot_iso=image, devices=isolated, delay=.085, captures=temp) as (keys, snap):
        keys("f3")
        time.sleep(.5)
        expect_pair_error("virtio-net: No DHCP lease", "lease")


def offline_demo():
    # A new boot must have lost the forgotten key. No network and no COM1 peer.
    keys("f3")
    time.sleep(.5)
    type_line("gateway status")
    wait_for("No key. Demo mode", "forgotten")
    expect_pair_error("Intel 8260: Wi-Fi link down" if desktop_wifi else "No supported network device", "absent")
    keys("meta_l", "ret")
    time.sleep(.4)
    type_line("hardware")
    until = time.monotonic()+15
    while time.monotonic()<until:
        pixels = subprocess.check_output([shutil.which("magick") or "convert", str(snap("offline")),
                                          "-depth", "8", "rgb:-"])
        # The local Hardware demo requests a 560px window. At 1280x720
        # its active caption sits above Run, with a white title at the left.
        for x in (160, 721):
            start = (60*1280+x)*3
            if (pixels[start+3*5:start+3*555].count(bytes.fromhex("254B50")) > 490
                    and pixels[start+3*561:start+3*562] != bytes.fromhex("254B50")):
                return
    raise AssertionError("Missing offline Hardware window")


def provision():
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    runpy.run_path("scripts/make-home.py")["prepare"](disk,4*1024**2)
    if not live:
        provision_tls()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        disk = temp/"home"
        image = temp/("production.iso" if live else "fixture.iso")
        provision()
        devices = ("-drive", f"file={disk},if=none,id=home,format=raw", "-device", "virtio-blk-pci,drive=home",
                   "-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
        if live:
            shutil.copyfile("build/kui.iso", image)
            live_vector()
        elif not desktop_wifi:
            pairing_errors()
        for label, test in [("first", guest_pair), ("again", guest_check)]:
            with boot(temp, label, boot_iso=image, devices=devices, delay=.085, captures=temp) as (keys, snap):
                test()
            if desktop_wifi:
                assert b"[net] Intel 8260 online, DHCP bound" in (temp/(label+".log")).read_bytes()
            if secret in disk.read_bytes() or secret in (temp/(label+".log")).read_bytes():
                raise AssertionError("unexpected plaintext on disk or serial")
        if desktop_wifi:
            with boot(temp, "disconnect", boot_iso=image, devices=devices, delay=.085,
                      captures=temp, controls=True) as (keys, snap, rpc):
                rpc("set_link", name="nic", up=False)
                keys("f3")
                time.sleep(.5)
                expect_pair_error("Intel 8260: Wi-Fi link down", "lost")
                history = (temp/"disconnect.log").read_text()
                assert "Intel 8260 offline: fixture disconnected" in history
                assert history.count("desktop disconnected, DMA off") == 1
                print("Simulated disconnect retired the interface once.")
        with boot(temp, "offline", boot_iso=image if desktop_wifi else None,
                  devices=devices[:4], delay=.085, captures=temp) as (keys, snap):
            offline_demo()
        print("Guest forget, demo fallback and plaintext checks passed")
