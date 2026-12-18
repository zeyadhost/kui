"""Guest DNS, TCP and TLS, using a disposable loopback server and CA."""
from pathlib import Path
from hashlib import sha256
import json
import select
import secrets
import shutil
import sys
import runpy
import socket
import ssl
import subprocess
import tempfile
import struct
import zlib
import threading
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/https").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", ":": "shift+semicolon"}


def openssl(*args):
    subprocess.run(["openssl", *args], cwd=temp, check=True, stderr=subprocess.PIPE)


def peer():
    try:
        for name in ("ok.test", "bad.test", "ok.test"):
            query, sender = udp.recvfrom(1024)
            qname = b"".join(bytes([len(part)]) + part.encode() for part in name.split("."))
            assert query[12:] == qname + bytes.fromhex("0000010001"), query
            print("DNS question", name, flush=True)
            udp.sendto(query[:2]+bytes.fromhex("81800001000100000000")+query[12:] +
                       bytes.fromhex("c00c000100010000003c00040a000202"), sender)
            sock, _ = tcp.accept()
            sock.settimeout(9)
            try:
                with sock, context.wrap_socket(sock, server_side=True) as channel:
                    assert not results
                    request = channel.recv(2048)
                    assert request.startswith(b"GET /hello HTTP/1.1\r\nHost: ok.test:")
                    channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\nverified reply\n")
                    results.append("ok")
            except (ssl.SSLError, ConnectionError):
                assert results
                results.append("refused")
    except Exception as e:
        print("Server exception", repr(e), flush=True)
        raise


def radio_peer(monid=False):
    # Simulate the module protocol only. The guest TLS client still talks
    # to a real TLS server, over the second emulated UART with no NIC.
    with socket.socket(socket.AF_UNIX) as radio:
        radio.connect(str(temp/"radio"))
        radio.settimeout(45)
        stream = radio.makefile("rb")
        connected = monid
        remaining = 2 if monid else 1
        host = "api.monid.ai" if monid else "ok.test"
        total = 0

        def send(data):
            nonlocal total
            radio.sendall(data)
            total += len(data)

        while True:
            line = stream.readline()
            if not line:
                return
            total += len(line)
            cmd = line.decode().strip()
            if cmd == "AT+CWJAP":
                connected = True
            if cmd in ("AT", "ATE0", "AT+CWJAP", "AT+CIPMUX=0", "AT+CIPRECVTYPE=1"):
                send(b"\r\nOK\r\n")
            elif cmd == "AT+CWSTATE?":
                state = 2 if connected else 4
                send(f'\r\n+CWSTATE:{state},"fixture"\r\n\r\nOK\r\n'.encode())
            elif cmd == 'AT+CIPDOMAIN="ok.test"':
                send(b"\r\n+CIPDOMAIN:192.0.2.55\r\n\r\nOK\r\n")
            elif cmd == f'AT+CIPSTART="TCP","{host}",443':
                start = time.monotonic()
                total = len(line)
                peer = socket.create_connection(tcp.getsockname(), timeout=5)
                send(b"\r\nCONNECT\r\n\r\nOK\r\n")
            elif cmd.startswith("AT+CIPSEND="):
                send(b"\r\nOK\r\n>")
                count = int(cmd.split("=")[1])
                total += count
                peer.sendall(stream.read(count))
                send(b"\r\nSEND OK\r\n")
            elif cmd.startswith("AT+CIPRECVDATA="):
                size = int(cmd.split("=")[1])
                data = peer.recv(size)
                assert data
                send(f"\r\n+CIPRECVDATA:{len(data)},".encode()+data+b"\r\nOK\r\n")
            elif cmd == "AT+CIPCLOSE":
                peer.close()
                send(b"\r\nOK\r\n")
                remaining -= 1
                if monid:
                    name = "inspect" if remaining else "run"
                    print(f"{name} UART {total} bytes in {time.monotonic()-start:.3f} s")
                if not remaining:
                    return
            else:
                raise AssertionError(cmd)


def command(line, expected, label):
    keys(*(codes.get(c, c) for c in line), "ret")
    deadline = time.monotonic()+12
    while True:
        text = rows(snap(label))
        if expected in text:
            print(expected, flush=True)
            return
        if time.monotonic() >= deadline:
            raise AssertionError((expected, text))


def reddit_test():
    # Every packet is to a loopback fixture. Verify the complete request,
    # including the quote and the client-controlled endpoint.
    def respond(op, term, pricing="PER_CALL", value=.00188, posts=None):
        query, sender = udp.recvfrom(1024)
        assert query[12:] == b"\x03api\x05monid\x02ai\0\0\1\0\1"
        udp.sendto(query[:2]+bytes.fromhex("81800001000100000000")+query[12:] +
                   bytes.fromhex("c00c000100010000003c00040a000202"), sender)
        sock, _ = tcp.accept()
        with sock, context.wrap_socket(sock, server_side=True) as channel:
            with channel.makefile("rb") as source:
                assert source.readline() == f"POST /v1/{op} HTTP/1.1\r\n".encode()
                h = dict(line.rstrip().split(b": ", 1) for line in iter(source.readline, b"\r\n"))
                assert h[b"Authorization"] == b"Bearer " + token
                request = json.loads(source.read(int(h[b"Content-Length"])))
                target = dict(provider="scrapecreators", endpoint="/reddit/search")
                result = dict(target, price=dict(type=pricing, amount=dict(currency="USD", value=value)))
                if op == "run":
                    params = dict(query=term, sort="relevance", filter="posts", trim=True)
                    target.update(maxCost=.00188, input=dict(queryParams=params))
                    result.update(status="COMPLETED", providerResponse=dict(httpStatus=200),
                                  output=dict(posts=posts), billing={"reportedCost": dict(
                                      currency="USD", unit="MICRO_DOLLAR", value=1880)})
                assert request == target
                raw = json.dumps(result).encode()
                channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % len(raw) + raw)

    def search(term):
        keys("ctrl+a", *term, "ret", "ret")

    def quiet():
        assert not select.select([tcp, udp], [], [], .6)[0], "Unexpected retry or billed call"

    # Compact 1280x720. Compare just the status and results, excluding
    # the blinking editor and live desktop counters.
    def screen(name, digest):
        deadline = time.monotonic() + 4
        while True:
            pixels = editor["region"](snap("reddit-" + name), "674x331+301+182")
            actual = sha256(pixels).hexdigest()[:20]
            if actual == digest:
                return
            assert time.monotonic() < deadline, (name, actual)

    udp.settimeout(10)
    tcp.settimeout(6)
    with boot(temp, "reddit", devices=devices+net, delay=.11, captures=out, boot_iso=iso) as (keys, snap):
        keys("meta_l", "ret")
        time.sleep(.4)
        keys("slash", *"reddit", "ret")
        snap("reddit-ready")
        search("kernel")
        screen("pending", "dfcabaf5d03efcb7aacc")
        respond("inspect", "kernel")
        posts = [dict(title=f"Scheduler design {i}", author="guest", subreddit="osdev", score=70+i)
                 for i in range(12)]
        respond("run", "kernel", posts=posts)
        quiet()
        screen("results", "0341e2b884473796f4db")
        keys("pgdn")
        screen("next", "b8350f532bf86ce39f0d")
        keys("pgup", "ret")
        screen("return", "0341e2b884473796f4db")
        quiet()
        search("metered")
        respond("inspect", "metered", "PER_RESULT")
        quiet()
        screen("metered", "537d505c7315af29f402")
        search("changed")
        respond("inspect", "changed", value=.00189)
        quiet()
        screen("changed", "c66406bfaf77c356d7a5")
        search("empty")
        respond("inspect", "empty")
        respond("run", "empty", posts=[])
        quiet()
        screen("empty", "54ffd147b164e06cd203")
        search("echo")
        respond("inspect", "echo")
        posts[0]["title"] = token.decode()
        respond("run", "echo", posts=posts)
        quiet()
        screen("secret", "f0405c98e508288b87b2")
        search("limit")
        quiet()
        screen("limit", "4eb785d9a2c1ed382dc7")
    assert token not in (out/"reddit.log").read_bytes()
    print("Reddit desktop search and shared reservation limits passed")


with tempfile.TemporaryDirectory() as tmp, socket.socket() as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp:
    temp = Path(tmp)
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    openssl("req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            "-keyout", "root.key", "-out", "ca.pem", "-subj", "/CN=Test root",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("x509", "-in", "ca.pem", "-outform", "der", "-out", "ca.der")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
            "-out", "server.csr", "-subj", "/CN=ok.test")
    (temp/"ext").write_text("subjectAltName=DNS:ok.test,DNS:api.monid.ai\nbasicConstraints=CA:FALSE\n")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "root.key",
            "-CAcreateserial", "-days", "1", "-out", "server.pem", "-extfile", "ext")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(temp/"server.pem", temp/"server.key")
    # Provision a local trust anchor on the home disk. The guest disallows
    # networking in jobs with a /data grant.
    disk = temp/"home"
    runpy.run_path("scripts/make-home.py")["prepare"](disk, 4*1024**2)
    ca = (temp/"ca.der").read_bytes()
    path = b"/home/ca.der"
    payload = struct.pack("<5I", 0o100644, 1000, 1000, len(path), len(ca)) + path + ca
    tools = "--monid-tools" in sys.argv
    reddit = "--reddit" in sys.argv or tools
    popup = "--provider-keys" in sys.argv or reddit
    monid = "--monid" in sys.argv or popup
    if monid:
        token = secrets.token_hex(16).encode()
    if monid and (not popup or reddit):
        path = b"/home/monid.env"
        data = b"MONID_API_KEY=" + token + b"\n"
        payload += struct.pack("<5I", 0o100600, 1000, 1000, len(path), len(data)) + path + data
    if tools:
        # Give /resume a real, harmless stored document with an interval query.
        framed = (b']]>openui:content\nroot = Window("Clock", 400, 180, [Text(clock.time)])\n'
                  b'clock = Query("sys.rtc", {}, null, 1)\n\n]]>openui:end\n')
        for path, mode, data in [(b"/home/.kui-openui", 0o40700, b""),
                                 (b"/home/.kui-openui/latest", 0o100600, framed)]:
            payload += struct.pack("<5I", mode, 0, 0, len(path), len(data)) + path + data
    header = struct.pack("<8sQI", b"KUIHOME1", 1, len(payload))
    with disk.open("r+b") as f:
        f.seek(disk.stat().st_size//2)
        f.write((header+struct.pack("<I", zlib.crc32(header+payload))).ljust(512,b"\0")+payload)
    devices = ("-drive", f"file={disk},if=none,id=home,format=raw", "-device", "virtio-blk-pci,drive=home")
    for s in (udp, tcp):
        s.bind(("127.0.0.1", 0))
        s.settimeout(45)
    tcp.listen(4)
    net = ("-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
    uart = ("-chardev", f"socket,id=radio,path={temp/'radio'},server=on,wait=off",
            "-device", "isa-serial,index=1,chardev=radio")
    if monid:
        # Replace the roots only in this disposable ISO. The desktop fixture
        # also directs DNS and HTTPS to loopback ports on the host.
        root = temp/"root"
        shutil.copytree("build/iso_root", root)
        sdk = root/"boot/sdk.bin"
        data = sdk.read_bytes()
        offset = 0
        while offset < len(data):
            n, size = struct.unpack_from("<HI", data, offset)
            start = offset + 6 + n
            if data[offset+6:start] == b"/usr/share/roots.der":
                bundle = struct.pack("<H", len(ca)) + ca
                sdk.write_bytes(data[:offset+2] + struct.pack("<I", len(bundle)) +
                                data[offset+6:start] + bundle + data[start+size:])
                break
            offset = start + size
        else:
            raise AssertionError("CA bundle missing")
        if reddit:
            subprocess.run(["build/tools/sdk/bin/musl-gcc", "-Os", "-march=x86-64", "-mno-avx",
                            "-static", "-fno-pie", "-no-pie", "-Wl,-z,separate-code",
                            "-Ibuild/tools/bearssl-0.6/inc", f"-DMONID_FIXTURE={tcp.getsockname()[1]}",
                            f'-DFIXTURE_DNS="10.0.2.2:{udp.getsockname()[1]}"', "-o", root/"boot/monid.elf",
                            "userspace/monid.c", "build/tools/bearssl-0.6/build/libbearssl.a"], check=True)
            subprocess.run([sys.executable, "scripts/pack-bin.py", root/"boot"], check=True)
        iso = temp/"client.iso"
        subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J",
                        "-b", "boot/limine/limine-bios-cd.bin", "-no-emul-boot",
                        "-boot-load-size", "4", "-boot-info-table", root, "-o", iso],
                       check=True, stderr=subprocess.PIPE)
        if popup:
            editor = runpy.run_path("scripts/check-provider-keys.py")
            if tools:
                runpy.run_path("scripts/check-monid-tools.py")["check"](
                    boot, temp, devices+net, iso, editor, disk, token, udp, tcp, context)
                sys.exit(0)
            with boot(temp, "enter", devices=devices + (net if reddit else ()), captures=temp, delay=.105,
                      boot_iso=iso) as (keys, snap):
                if reddit:
                    # With only the legacy CLI file, the native window must
                    # refuse locally before inspecting or reserving a call.
                    keys("meta_l", "down", "right", "ret")
                    time.sleep(.35)
                    keys(*"linux", "ret")
                    time.sleep(.6)
                    pixels = editor["region"](snap("reddit-no-key"), "674x331+301+182")
                    assert sha256(pixels).hexdigest()[:20] == "8ff1cc356a20a8275311"
                    assert not select.select([tcp, udp], [], [], .2)[0]
                    shutil.copyfile(temp/"reddit-no-key.png", out/"reddit-no-key.png")
                    keys("esc")
                editor["enter"](keys, "monid", token)
            editor["verify_disk"](disk, "monid", token)
            assert token not in (temp/"enter.log").read_bytes()
        if reddit:
            reddit_test()
            sys.exit(0)
        with boot(temp, "monid", devices=devices+uart, delay=.09, captures=out,
                  boot_iso=iso) as (keys, snap):
            radio = threading.Thread(target=radio_peer, args=(True,), daemon=True)
            radio.start()
            keys("f3")
            time.sleep(.5)
            keys("m", "o", "n", "i", "d", "spc", "minus", "w", "ret")
            tcp.settimeout(10)
            for op in ("inspect", "run"):
                conn, _ = tcp.accept()
                conn.settimeout(10)
                with conn, context.wrap_socket(conn, server_side=True) as channel:
                    source = channel.makefile("rb")
                    target = "run?output=omit" if op == "run" else "inspect"
                    assert source.readline() == f"POST /v1/{target} HTTP/1.1\r\n".encode()
                    headers = dict(line.rstrip().split(b": ", 1) for line in
                                   iter(source.readline, b"\r\n"))
                    assert headers[b"Authorization"] == b"Bearer " + token
                    body = source.read(int(headers[b"Content-Length"]))
                    request = json.loads(body)
                    assert request["endpoint"] == "/reddit/search"
                    assert request["provider"] == "scrapecreators"
                    if op == "run":
                        assert request["maxCost"] == .002 and request["input"]["queryParams"]
                    result = dict(provider=request["provider"], endpoint=request["endpoint"],
                                  price=dict(type="PER_CALL", amount=dict(currency="USD", value=.00188)))
                    if op == "run":
                        result.update(status="COMPLETED", providerResponse=dict(httpStatus=200),
                                      outputSizeBytes=103164, billing={"reportedCost": dict(
                                          currency="USD", unit="MICRO_DOLLAR", value=1880)})
                    raw = json.dumps(result).encode()
                    print(f"{op} JSON request {len(body)} B, response {len(raw)} B", flush=True)
                    channel.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"
                                    b"5\r\n" + raw[:5] + b"\r\n%x\r\n" % (len(raw)-5) +
                                    raw[5:] + b"\r\n0\r\n\r\n")
                    source.close()
            radio.join(10)
            assert not radio.is_alive()
            deadline = time.monotonic() + 10
            while "COMPLETED charged USD 0.001880" not in rows(snap("monid-run")):
                assert time.monotonic() < deadline, "missing guest completion"
            # The first invocation owns slot 0. Stand in for four other
            # processes and require a local refusal with the UART offline.
            for slot in range(1, 5):
                keys(*(codes.get(c, c) for c in f"touch /tmp/.monid-call-{slot}"), "ret")
                time.sleep(.45)
            keys("m", "o", "n", "i", "d", "spc", "minus", "w", "ret")
            deadline = time.monotonic() + 8
            while "Boot budget exhausted" not in " ".join(rows(snap("monid-limit"))):
                assert time.monotonic() < deadline, "missing guest budget refusal"
        assert token not in (out/"monid.log").read_bytes()
        print("Monid ESP-AT and chunked TLS response passed")
        sys.exit(0)
    results = []
    with boot(temp, "tls", devices=net+devices, delay=.085, captures=out) as (keys, snap):
        worker = threading.Thread(target=peer, daemon=True)
        worker.start()
        keys("f3")
        time.sleep(.45)
        command("cat /etc/resolv.conf", "nameserver 10.0.2.3", "dhcp")
        fetch = f"fetch -r 10.0.2.2:{udp.getsockname()[1]} "
        url = f"https://ok.test:{tcp.getsockname()[1]}/hello"
        command(fetch+"-c /home/ca.der "+url, "verified reply", "valid")
        command(fetch+"-c /home/ca.der "+url.replace("ok.test","bad.test"), "fetch: TLS failed 56", "name")
        command(fetch+url, "fetch: TLS failed 62", "trust")
        worker.join(10)
        assert results == ["ok", "refused", "refused"], results
    print("Guest DNS, TLS, hostname and trust checks passed")
    with boot(temp, "wifi", devices=devices+uart, delay=.09, captures=out) as (keys, snap):
        radio = threading.Thread(target=radio_peer, daemon=True)
        radio.start()
        keys("f3")
        time.sleep(.5)
        # COM2 responds, but its station is disconnected and there is no Ethernet NIC.
        command("gateway pair", "ESP-AT offline. Run fetch -w reconnect", "gateway-station")
        command("fetch -w reconnect", "Wi-Fi station online", "station")
        command("resolve -w ok.test","192.0.2.55","wifi-dns")
        keys(*[codes.get(c, c) for c in "fetch -w -c /home/ca.der https://ok.test/hello"], "ret")
        tcp.settimeout(10)
        conn, _ = tcp.accept()
        conn.settimeout(10)
        with conn, context.wrap_socket(conn, server_side=True) as channel:
            assert channel.recv(2048).startswith(b"GET /hello HTTP/1.1")
            channel.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"
                            b"c\r\nradio reply\n\r\n0\r\n\r\n")
        radio.join(12)
        assert not radio.is_alive()
        assert "radio reply" in rows(snap("radio"))
    print("ESP-AT emulation and chunked TLS response passed")
