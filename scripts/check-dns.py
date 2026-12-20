"""Exercise unmodified musl getaddrinfo over an isolated QEMU Unix socket."""
import os
import runpy
import socket
import struct
import tempfile
import threading
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/dns").resolve()
out.mkdir(exist_ok=True)
mac = bytes.fromhex("020000000001")
server = socket.inet_aton("192.0.2.1")
guest = socket.inet_aton("192.0.2.10")
questions = []


def reply(frame):
    # Only the one virtual link inside this fixture exists. Offer a lease
    # with a resolver different from both the QEMU and guest defaults.
    client = frame[6:12]
    if frame[12:14] == b"\x08\x06" and frame[38:42] == server:
        return (client + mac + bytes.fromhex("08060001080006040002") +
                mac + server + client + guest)
    if frame[12:14] != b"\x08\x00" or frame[23] != 17:
        return
    src, dst, size = struct.unpack_from("!HHH", frame, 34)
    request = frame[42:34+size]
    if dst == 67:
        kind = {1: 2, 3: 5}[request[242]]
        answer = (b"\x02" + request[1:16] + guest + server + request[24:240] +
                  bytes([53, 1, kind, 54, 4]) + server + bytes([3, 4]) + server +
                  bytes([6, 4]) + server + bytes([1, 4, 255, 255, 255, 0, 255]))
        answer = answer.ljust(300, b"\0")
    elif dst == 53:
        assert frame[30:34] == server
        assert request[12:] == b"\x07fixture\x04test\x00\x00\x01\x00\x01"
        questions.append(request[12:])
        answer = (request[:2] + bytes.fromhex("81800001000100000000") + request[12:] +
                  bytes.fromhex("c00c000100010000003c0004") + socket.inet_aton("192.0.2.42"))
    else:
        return
    udp = struct.pack("!HHHH", dst, src, len(answer)+8, 0) + answer
    header = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20+len(udp), 1, 0, 64, 17, 0, server, guest)
    total = sum(struct.unpack("!10H", header))
    while total > 65535:
        total = (total & 65535) + (total >> 16)
    return (client + mac + b"\x08\x00" + header[:10] +
            struct.pack("!H", 65535-total) + header[12:] + udp)


def serve():
    conn, _ = link.accept()
    with conn, conn.makefile("rb") as f:
        while prefix := f.read(4):
            length, = struct.unpack("!I", prefix)
            assert 42 <= length <= 2048
            data = reply(f.read(length))
            if data:
                conn.sendall(struct.pack("!I", len(data)) + data)


with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as link:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    link.bind(str(temp / "link"))
    link.listen(1)
    threading.Thread(target=serve, daemon=True).start()
    model = os.getenv("KUI_NIC", "virtio")
    device, name = {
        "virtio": ("virtio-net-pci,disable-legacy=on", "virtio-net"),
        "rtl8139": ("rtl8139", "RTL8139"),
        "e1000": ("e1000", "Intel e1000"),
    }[model]
    devices = ("-netdev", f"stream,id=lab,server=off,addr.type=unix,addr.path={temp/'link'}",
               "-device", f"{device},netdev=lab")
    with boot(temp, "resolver", devices=devices, delay=.1, captures=out) as (keys, snap):
        log = (out / "resolver.log").read_text()
        assert f"[net] {name} online" in log, log
        assert "dns=192.0.2.1 (DHCP bound)" in log, log
        keys("f3")
        time.sleep(.5)
        keys(*"resolve", "spc", *"fixture", "dot", *"test", "ret")
        deadline = time.monotonic()+10
        while "192.0.2.42" not in (lines := rows(snap("lookup"))):
            assert time.monotonic() < deadline, (lines, questions)
        assert questions
    print(f"{name}: DHCP-supplied DNS and musl getaddrinfo passed on an isolated link")
