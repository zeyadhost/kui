#!/usr/bin/env python3
"""Drive the stock guest via F3. Only QEMU's host loopback alias is used."""
from pathlib import Path
import re
import runpy
import select
import socket
import struct
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/print").resolve()
out.mkdir(exist_ok=True)
net = ("-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
media = {
    "letter": (b"na_letter_8.5x11in", 5100, 6600, 612, 792),
    "a4": (b"iso_a4_210x297mm", 4960, 7015, 595, 841),
    "a5": (b"iso_a5_148x210mm", 3496, 4960, 419, 595),
}
requested = [b"document-format-supported", b"pwg-raster-document-type-supported",
             b"pwg-raster-document-resolution-supported", b"media-supported"]


def raster(data, paper):
    name, width, height, pw, ph = media[paper]
    assert data[:13] == b"RaS2PwgRaster"
    header = data[4:1800]
    assert header[1732:].rstrip(b"\0") == name
    for offset, value in {276: 600, 280: 600, 352: pw, 356: ph, 372: width,
                          376: height, 384: 8, 388: 8, 392: width, 396: 0,
                          400: 18, 420: 1, 452: 1}.items():
        assert struct.unpack_from(">I", header, offset)[0] == value, offset
    # Independently expand PWG repeated lines and pixel runs. Require ink
    # in both the practice block and code, full bottom margin and exact EOF.
    pos, y, content, code = 1800, 0, False, False
    while y < height:
        lines = data[pos] + 1
        pos += 1
        x = 0
        while x < width:
            n, pixel = data[pos:pos+2]
            pos += 2
            assert n < 128 and pixel in (0, 255)
            if pixel == 0:
                assert 300 <= y < 2500
                content |= 480 <= y < 1600
                code |= 1872 <= y < 2448
            x += n + 1
        assert x == width
        y += lines
    assert y == height and pos == len(data) and content and code
    print(f"{paper} {width}x{height}: {width*height} samples, {pos} bytes", flush=True)


def attribute(tag, name, value):
    return struct.pack(">BH", tag, len(name)) + name + struct.pack(">H", len(value)) + value


def request(conn, printing, paper):
    conn.settimeout(12)
    with conn.makefile("rb") as stream:
        assert stream.readline() == b"POST /ipp/print HTTP/1.1\r\n"
        headers = dict(line.strip().split(b": ", 1) for line in iter(stream.readline, b"\r\n"))
        assert headers[b"Host"] == host and headers[b"Content-Type"] == b"application/ipp"
        size = int(headers[b"Content-Length"])
        assert 9 <= size <= 128 * 1024
        data = stream.read(size)
        assert len(data) == size
    prefix = struct.pack(">BBHIB", 2, 0, 2 if printing else 11, 1 if printing else 2, 1)
    prefix += attribute(0x47, b"attributes-charset", b"utf-8")
    prefix += attribute(0x48, b"attributes-natural-language", b"en")
    prefix += attribute(0x45, b"printer-uri", b"ipp://" + host + b"/ipp/print")
    prefix += attribute(0x42, b"requesting-user-name", b"kui")
    if not printing:
        for i, value in enumerate(requested):
            prefix += attribute(0x44, b"" if i else b"requested-attributes", value)
        assert data == prefix + b"\x03"
        return
    prefix += attribute(0x42, b"job-name", b"OpenUI receipt")
    prefix += attribute(0x49, b"document-format", b"image/pwg-raster") + b"\x02"
    prefix += attribute(0x44, b"media", media[paper][0])
    prefix += attribute(0x44, b"sides", b"one-sided")
    prefix += attribute(0x21, b"copies", struct.pack(">I", 1)) + b"\x03"
    assert data.startswith(prefix)
    raster(data[len(prefix):], paper)


def respond(conn, case, paper, job=None):
    request(conn, job is not None, paper)
    if case == "timeout":
        time.sleep(9)
        return
    if case == "http":
        conn.sendall(b"HTTP/1.1 503 Offline\r\nContent-Length: 0\r\n\r\n")
        return
    data = struct.pack(">BBHIB", 2, 0, 0x040a if case == "ipp" else 0, 1 if job else 2, 1)
    data += attribute(0x47, b"attributes-charset", b"utf-8")
    data += attribute(0x48, b"attributes-natural-language", b"en")
    if job:
        data += b"\x02" + attribute(0x21, b"job-id", struct.pack(">I", job))
        data += attribute(0x23, b"job-state", struct.pack(">I", 5))
    else:
        data += b"\x04" + attribute(0x49, requested[0], b"image/jpeg")
        if case != "format":
            data += attribute(0x49, b"", b"image/pwg-raster")
        data += attribute(0x44, requested[1], b"black_1" if case == "gray" else b"sgray_8")
        data += attribute(0x32, requested[2], struct.pack(">IIB", 600, 300 if case == "dpi" else 600, 3))
        data += attribute(0x44, requested[3], b"other" if case == "media" else media[paper][0])
    data += b"\x03"
    header = b"HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\n"
    if case == "chunked":
        conn.sendall(header + b"Transfer-Encoding: chunked\r\n\r\n"
                     + b"4\r\n" + data[:4] + b"\r\n%x\r\n" % (len(data)-4)
                     + data[4:] + b"\r\n0\r\n\r\n")
    else:
        conn.sendall(header + b"Content-Length: %d\r\n\r\n" % len(data)
                     + (data[:-1] if case == "short" else data))


def run(case, expected, paper="a4", job=None):
    target = host.decode() if case != "refused" else f"10.0.2.2:{unused.getsockname()[1]}"
    cmd = f"print {target} {paper}"
    keys(*({" ": "spc", ".": "dot", ":": "shift+semicolon"}.get(c, c) for c in cmd), "ret")
    if case != "refused":
        with server.accept()[0] as conn:
            respond(conn, case if not job or case == "chunked" else "ok", paper)
        if job:
            with server.accept()[0] as conn:
                respond(conn, case, paper, job)
    deadline = time.monotonic() + 10
    while True:
        text = rows(snap(case))
        if expected in text:
            break
        assert time.monotonic() < deadline, (expected, text)
    if job:
        assert any(re.fullmatch(r"600 dpi sgray_8 / code [A-Z2-7]{8}", s) for s in text), text
        if case in ("short", "ipp"):
            assert "Check queue before resubmitting" in text
    assert not select.select([server], [], [], .25)[0], "unexpected connection or replay"
    print(expected, flush=True)


with tempfile.TemporaryDirectory() as tmp, socket.socket() as server, socket.socket() as unused:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    server.bind(("127.0.0.1", 0))
    unused.bind(("127.0.0.1", 0))  # bound but deliberately not listening
    host = f"10.0.2.2:{server.getsockname()[1]}".encode()
    server.listen()
    server.settimeout(10)
    with boot(temp, "print", devices=net, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.45)
        run("letter", "IPP accepted job 31: processing", "letter", 31)
        run("chunked", "IPP accepted job 32: processing", "a4", 32)
        run("a5", "IPP accepted job 33: processing", "a5", 33)
        run("format", "Missing image/pwg-raster")
        run("gray", "Missing sgray_8")
        run("dpi", "Missing PWG 600 dpi")
        run("media", "Media not advertised")
        run("http", "HTTP status 503")
        run("ipp", "IPP status 0x040a", job=34)
        run("short", "Truncated HTTP reply", job=35)
        run("refused", "Connection refused")
        run("timeout", "Printer timeout")
print("Guest IPP passed: 3 media, 9 failure paths, no repeated submission")
