"""Exercise streamed OpenUI states in the default 1280x720 Compact guest."""
from pathlib import Path
import runpy
import socket
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
out = Path("build/generated-tests").resolve()
out.mkdir(exist_ok=True)
source = r'''root = Window("Network report", 420, 540, [empty, blank, hosts, text, error])
empty = Table([Col("Connection", []), Col("Address", [])])
blank = Table([])
hosts = Table([Col("Host", ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf"])])
text = Text("Local network\nGateway available\nDNS configured\nChecking addresses\nNo active leases\nRetrying\nNext check in 30 seconds")
error = Callout("error", "Connection lost", "Check the serial link.")'''


def capture(name):
    data = subprocess.check_output(["magick", str(snap(name)), "-depth", "8", "rgb:-"])
    assert len(data) == 1280 * 720 * 3

    def pixel(x, y):
        i = (y * 1280 + x) * 3
        return int.from_bytes(data[i:i+3], "big")

    return pixel


def ink(pixel, x, y, width):
    return {(i, j) for i in range(width) for j in range(16)
            if pixel(x+i, y+j) >> 16 < 160}


with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as uart:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "generated", captures=out, manual_bridge=True) as (keys, snap):
        uart.connect(str(temp / "uart"))

        def send(line):
            uart.sendall((line + "\n").encode())
            time.sleep(.06)

        send("KUI_SYNCED:1")
        send("KUI_PONG")
        send("KUI_BEGIN")
        waiting = capture("loading")
        assert ink(waiting, 174, 93, 112) and ink(waiting, 168, 152, 80)
        # No Save button in the right half of the loading window.
        assert all(waiting(x, y) == 0xEDF3F2 for x in range(430, 680)
                   for y in range(93, 147))
        for line in source.splitlines():
            send("OUI:" + line)
        send("KUI_END")
        ready = capture("generated")
        # With and without column headers, the same 'No rows' fits on one line.
        # Normalize Inter antialiasing against the two different backgrounds.
        # Muted ink has red 0x47. Rounding can move coverage by one percent.
        assert ink(ready, 744, 117, 96)
        for i in range(96):
            for j in range(16):
                cell = (255 - (ready(744+i, 117+j) >> 16)) / (255 - 0x47)
                body = (237 - (ready(744+i, 153+j) >> 16)) / (237 - 0x47)
                assert abs(cell - body) < .01, (i, j)
        # Five data lines and the omitted count. The sixth text line ends in
        # three separated dots before the next child's error bar and mask.
        for i in range(6):
            assert ink(ready, 744, 209 + i*20, 96)
        assert {x for x, y in ink(ready, 788, 423, 16)} == {0, 4, 8}
        assert all(ready(x, 460) == 0xA03535 for x in range(738, 741))
        assert any(ready(x, y) == 0xA03535 for x in range(746, 762) for y in range(453, 469))
        assert all(ready(x, 503) == 0x748A8C for x in range(1040, 1128))
print("Generated loading, empty tables, continuation, ellipsis, error and Save passed")
