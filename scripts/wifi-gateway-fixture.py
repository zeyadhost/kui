"""Phone and Gateway for check-wifi-https.py --gateway. No upstream network."""
import base64
import json
import secrets
import select
import shutil
import ssl
import subprocess
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric.x25519 import (
    X25519PrivateKey,
    X25519PublicKey,
)
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def seal(publication, key):
    pub = base64.urlsafe_b64decode(publication["pub"] + "=")
    digest = int.from_bytes(sha256(pub).digest()[:5], "big")
    code = "".join("0123456789ABCDEFGHJKMNPQRSTVWXYZ"[(digest >> i) & 31]
                   for i in range(35, -1, -5)).encode()
    assert code == publication["code"].encode()
    private = X25519PrivateKey.generate()
    shared = private.exchange(X25519PublicKey.from_public_bytes(pub))
    secret = HKDF(algorithm=hashes.SHA256(), length=32, salt=sha256(code).digest(),
                  info=b"kui-openui-key-v1").derive(shared)
    iv = secrets.token_bytes(12)
    return {"eph": encode(private.public_key().public_bytes_raw()), "nonce": encode(iv),
                "ct": encode(AESGCM(secret).encrypt(iv, key.encode(), code))}


def serve(tmp, server, mode):
    token, key = encode(secrets.token_bytes(32)), secrets.token_hex(20)
    private = [token, key]
    fetches = 0
    for index in range(6):
        host = "api.thesys.dev" if index < 2 or index == 5 else "kernelui.pages.dev"
        cert = "wrong.test" if not index and mode == "success" else host
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
        ctx.load_cert_chain(tmp/(cert+".pem"), tmp/(cert+".key"))
        conn, _ = server.accept()
        conn.settimeout(6)
        if cert != host:
            try:
                with conn, ctx.wrap_socket(conn, server_side=True) as tls:
                    assert not tls.recv(1)
            except (ssl.SSLError, ConnectionError):
                pass
            continue
        with conn, ctx.wrap_socket(conn, server_side=True) as tls:
            f = tls.makefile("rb")
            first = f.readline().split()
            headers = {}
            while (line := f.readline()) != b"\r\n":
                name, value = line.split(b": ", 1)
                headers[name] = value.strip()
            assert headers[b"Host"].decode() == host
            if index < 5:
                assert b"Authorization" not in headers
            if index < 2:
                assert first[:2] == [b"HEAD", b"/v1/models"]
                tls.sendall(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                continue
            assert first[0] == b"POST"
            data = json.loads(f.read(int(headers[b"Content-Length"])))
            status, payload = 200, {}
            if index == 2:
                assert first[1] == b"/api/pair/publish"
                code = data["code"]
                private.append(code)
                sealed = seal(data, key)
                payload = {"token": token}
                if mode == "publish":
                    status = 409
            elif index < 5:
                assert first[1] == b"/api/pair/fetch"
                assert data == {"code": code, "token": token}
                fetches += 1
                if mode == "expiry":
                    status = 404
                elif fetches == 1:
                    status = 204
                else:
                    payload = sealed
            else:
                assert first[1] == b"/v1/chat/completions"
                assert headers[b"Authorization"] == b"Bearer " + key.encode()
                assert data["stream"] and data["messages"][1]["role"] == "user"
                if mode != "denied":
                    text = 'root = Text("Guest hello from the test model")'
                    if mode == "invalid":
                        text += '\nextra = FsWrite("x", "y")'
                    stream = "".join("data: "+json.dumps({"choices": [{"delta": {"content": s}}]})+
                                     "\r\n\r\n" for s in (text[:8], text[8:]))+"data: [DONE]\n\n"
                    tls.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                    parts = [stream[i:i+13].encode() for i in range(0, len(stream), 13)]
                    tls.sendall(b"".join(b"%x\r\n"%len(p)+p+b"\r\n" for p in parts)+b"0\r\n\r\n")
                    return private
                status = 401
            raw = b"" if status == 204 else json.dumps(payload).encode()
            tls.sendall(f"HTTP/1.1 {status} Fixture\r\nContent-Length: {len(raw)}\r\n\r\n".encode()+raw)
            # A five-second lease permits the first poll after three seconds.
            # Return 204, then require expiry before the next poll.
            if mode == "lease" and index == 3:
                assert status == 204
                return private
            if status >= 400:
                return private


def check(tmp, server, boot):
    initial = (tmp/"state").read_bytes()
    with ThreadPoolExecutor(1) as pool:
        for mode, expected in [
            ("success", "gateway: first statement rendered, done"),
            ("publish", "cannot publish"),
            ("expiry", "code never authorised"),
            ("lease", "DHCP lease expired"),
            ("denied", "authorised but no reply"),
            ("invalid", "reply is not a complete OpenUI"),
        ]:
            result = pool.submit(serve, tmp, server, mode)
            image = "lease.iso" if mode == "lease" else "gateway.iso"
            with boot(tmp, "pair", captures=tmp, boot_iso=tmp/image,
                      devices=("-netdev", "user,id=test", "-device",
                               "virtio-net-pci,netdev=test,disable-legacy=on")) as (_, snap):
                log = (tmp/"pair.log").read_text()
                assert expected in log and "[home] RAM only" in log
                assert all(value not in log for value in result.result(timeout=2))
                assert "check 2/2 DNS TCP TLS ok, HTTP 401" in log
                assert log.count("prompt sent") == int(mode in ("success", "invalid", "denied"))
                assert ("first statement rendered" in log) == (mode == "success")
                if mode == "lease":
                    assert "last fetch HTTP 204" in log
                    assert not select.select([server], [], [], 0)[0], "connection after expiry"
                if mode == "success":
                    assert "check 1/2 failed: TLS" in log and "first model chunk" in log
                    png = snap("reply")
                    # Only the fixture result after the code has been erased.
                    pixels = subprocess.check_output([shutil.which("magick") or "convert", str(png),
                        "-crop", "220x17+382+286", "+repage", "-depth", "8", "rgb:-"])
                    assert sha256(pixels).hexdigest() == "c03de4ae48a3eefa3d52927578ac1fe2531b03e93c34ec85d7b114d2acc2f0ed"
                    shutil.copyfile(png, "build/gateway-guest.png")
            assert initial == (tmp/"state").read_bytes()
            print("gateway", mode, "passed", flush=True)
    # Same loopback address, now no listener. The previous hostname, DNS
    # and authenticated sessions must not mask the failure.
    server.close()
    with boot(tmp, "errors", captures=tmp, boot_iso=tmp/"failures.iso",
              devices=("-netdev", "user,id=test", "-device",
                       "virtio-net-pci,netdev=test,disable-legacy=on")):
        log = (tmp/"errors.log").read_text()
        for reason in ("no DHCP lease", "DNS lookup failed", "TCP connection refused"):
            assert reason in log, reason
        assert initial == (tmp/"state").read_bytes()
        print("missing lease, DNS NXDOMAIN and TCP refusal passed")
