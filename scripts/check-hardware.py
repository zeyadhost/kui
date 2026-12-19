#!/usr/bin/env python3
"""Boot a production ISO. Check page flips, HDA PCM and Ring-3 network I/O."""
import runpy
import socket
import struct
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/hardware").resolve()
out.mkdir(exist_ok=True)


def click_chord(rpc):
    # Move from screen centre to the Play Chord button with PS/2 events.
    for _ in range(4):
        rpc("input-send-event", events=[
            {"type": "rel", "data": {"axis": "x", "value": -114}},
            {"type": "rel", "data": {"axis": "y", "value": 9}},
        ])
        time.sleep(.1)
    for down in (True, False):
        rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
        time.sleep(.2)


def exercise_echo(keys, snap, tcp, udp):
    port = tcp.getsockname()[1]
    keys("f3")
    time.sleep(.55)
    keys(*"netcheck", "spc", *str(port), "ret")
    expected = b"kui echo\0"
    peer, _ = tcp.accept()
    with peer:
        peer.settimeout(5)
        assert peer.recv(len(expected), socket.MSG_WAITALL) == expected
        # Deliver one reply over multiple reads.
        peer.sendall(expected[:3])
        time.sleep(.08)
        peer.sendall(expected[3:])
    data, addr = udp.recvfrom(1024)
    assert data == expected
    udp.sendto(data, addr)
    text = rows(snap("echo"))
    assert "TCP and UDP echo ok" in text, text


with tempfile.TemporaryDirectory() as folder, socket.socket() as tcp, \
        socket.socket(type=socket.SOCK_DGRAM) as udp:
    tcp.bind(("127.0.0.1", 0))
    tcp.listen(1)
    udp.bind(tcp.getsockname())
    tcp.settimeout(10)
    udp.settimeout(10)
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    wav = temp / "hda.wav"
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        inbound = reserve.getsockname()[1]
    devices = ("-audiodev", f"wav,id=audio,path={wav},out.frequency=48000",
               "-device", "intel-hda", "-device", "hda-output,audiodev=audio",
               "-netdev", f"user,id=nic,hostfwd=tcp:127.0.0.1:{inbound}-:8081", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
    with boot(temp, "drivers", delay=.09, captures=out, controls=True,
              devices=devices) as (keys, snap, rpc):
        log = (out / "drivers.log").read_text()
        for message in ("Bochs DISPI", "hardware page flips", "HD Audio codec=",
                        "virtio-net online", "DHCP bound"):
            assert message in log, log
        click_chord(rpc)
        snap("desktop")
        exercise_echo(keys, snap, tcp, udp)
        keys(*"audio","spc",*"test","ret")
        time.sleep(.75)
        assert "PCM played" in rows(snap("audio"))
        keys(*"netcheck", "spc", *"serve", "ret")
        time.sleep(.3)
        with socket.create_connection(("127.0.0.1", inbound), 4) as client:
            client.sendall(b"live")
            assert client.recv(4, socket.MSG_WAITALL) == b"live"
        text = rows(snap("accepted"))
        assert "TCP server ok" in text, text
    # Some QEMU backends leave the streaming RIFF lengths zero on SIGTERM.
    audio = wav.read_bytes()
    assert audio[:4] == b"RIFF" and audio[8:16] == b"WAVEfmt " and audio[36:40] == b"data"
    assert struct.unpack_from("<HHIIHH", audio, 20) == (1, 2, 48000, 192000, 4, 16)
    samples = struct.iter_unpack("<hh", audio[44:])
    assert sum(abs(l) > 100 and abs(r) > 100 for l, r in samples) > 1024
    assert sum(l*r < -10000 for l,r in struct.iter_unpack("<hh",audio[44:])) > 4096
    print("Bochs page flips, HDA playback, modern virtio-net, DHCP, TCP client/server and UDP passed")
