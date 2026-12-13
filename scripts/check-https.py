"""Guest DNS, TCP and TLS, using a disposable loopback server and CA."""
from pathlib import Path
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


def radio_peer():
    # Simulate the module protocol only. The guest TLS client still talks
    # to a real TLS server, over the second emulated UART with no NIC.
    with socket.socket(socket.AF_UNIX) as radio:
        radio.connect(str(temp/"radio"))
        radio.settimeout(45)
        stream = radio.makefile("rb")
        connected = False
        while True:
            line = stream.readline()
            if not line:
                return
            cmd = line.decode().strip()
            if cmd == "AT+CWJAP":
                connected = True
            if cmd in ("AT", "ATE0", "AT+CWJAP", "AT+CIPMUX=0", "AT+CIPRECVTYPE=1"):
                radio.sendall(b"\r\nOK\r\n")
            elif cmd == "AT+CWSTATE?":
                state = 2 if connected else 4
                radio.sendall(f'\r\n+CWSTATE:{state},"fixture"\r\n\r\nOK\r\n'.encode())
            elif cmd == 'AT+CIPDOMAIN="ok.test"':
                radio.sendall(b"\r\n+CIPDOMAIN:192.0.2.55\r\n\r\nOK\r\n")
            elif cmd == 'AT+CIPSTART="TCP","ok.test",443':
                peer = socket.create_connection(tcp.getsockname(), timeout=5)
                radio.sendall(b"\r\nCONNECT\r\n\r\nOK\r\n")
            elif cmd.startswith("AT+CIPSEND="):
                radio.sendall(b"\r\nOK\r\n>")
                peer.sendall(stream.read(int(cmd.split("=")[1])))
                radio.sendall(b"\r\nSEND OK\r\n")
            elif cmd.startswith("AT+CIPRECVDATA="):
                size = int(cmd.split("=")[1])
                data = peer.recv(size)
                assert data
                radio.sendall(f"\r\n+CIPRECVDATA:{len(data)},".encode()+data+b"\r\nOK\r\n")
            elif cmd == "AT+CIPCLOSE":
                peer.close()
                radio.sendall(b"\r\nOK\r\n")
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


with tempfile.TemporaryDirectory() as tmp, socket.socket() as tcp, socket.socket(type=socket.SOCK_DGRAM) as udp:
    temp = Path(tmp)
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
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
    disk = temp/"home"
    runpy.run_path("scripts/make-home.py")["prepare"](disk, 4*1024**2)
    ca = (temp/"ca.der").read_bytes()
    path = b"/home/ca.der"
    payload = struct.pack("<5I", 0o100644, 1000, 1000, len(path), len(ca)) + path + ca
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
    uart = ("-chardev", f"socket,id=radio,path={temp/'radio'},server=on,wait=off",
            "-device", "isa-serial,index=1,chardev=radio")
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
