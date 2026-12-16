"""Exercise streamed OpenUI states in the default 1280x720 Compact guest."""
from pathlib import Path
import runpy
import shutil
import socket
import subprocess
import tempfile
import time

from compact_pixels import colour, contrast, symbol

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
    data = subprocess.check_output([shutil.which("magick") or "convert", str(snap(name)), "-depth", "8", "rgb:-"])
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
        # Inter U+2026 has three dots on a four-pixel pitch in each string.
        for x, y in [(277, 93), (232, 158)]:
            assert {i for i, j in ink(waiting, x, y, 12)} == {0, 4, 8}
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
        send("KUI_BEGIN")
        send('OUI:root = Window("Status", 440, 280, [ok, warn])')
        send('OUI:ok = Callout("success", "Saved", "Stored on disk.")')
        send('OUI:warn = Callout("warning", "Low space", "Remove a saved tool.")')
        send("KUI_END")
        status = capture("status")
        for name, mask, x, y in [("success", "Info", 176, 94),
                                 ("warning", "Warning", 176, 146),
                                 ("error", "Error", 738, 450)]:
            fg, bg = status(x, y), status(x+3, y)
            assert (fg, bg) == (colour(name), colour("chrome")), (name, hex(fg), hex(bg))
            assert all(status(x+i, y+j) == fg for j in range(38) for i in range(3))
            assert all(status(x+i, y+10) == bg for i in [-1, 3])
            symbol(status, x+8, y+3, mask, fg)
            assert ink(status, x+30, y+2, 88) and ink(status, x+30, y+20, 88)
            ratio = contrast(fg, bg)
            print(f"{name} {fg:06X} on {bg:06X} contrast {ratio:.2f}")
            assert ratio >= 4.5, (name, ratio)
print("Generated loading, empty tables, continuation, ellipsis, error and Save passed")

# Fresh desktop for deterministic placement. Compare the live echo to a
# reference painted by the same guest, including after focus moves to a numeric TextField.
with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as uart:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "input", captures=out, manual_bridge=True) as (keys, snap):
        uart.connect(str(temp / "uart"))
        for line in ("KUI_SYNCED:1", "KUI_PONG", "KUI_BEGIN",
                     'OUI:root = Window("Typing", 440, 300, [field, echo, reference, gain])',
                     'OUI:$name = ""',
                     'OUI:field = Input("name", "Type here", null, null, $name)',
                     'OUI:echo = Text($name)', 'OUI:reference = Text("abc")', 'OUI:$gain = 12',
                     'OUI:gain = TextField("Gain", $gain)', "KUI_END"):
            uart.sendall((line + "\n").encode())
            time.sleep(.06)
        empty = capture("input-empty")
        assert ink(empty, 178, 96, 80) and not ink(empty, 175, 129, 80)
        keys("tab", "a", "c", "left", "b")
        edited = capture("input-edited")
        reference = ink(edited, 175, 153, 80)
        assert reference and ink(edited, 175, 129, 80) == reference
        keys("tab")
        blurred = capture("input-blurred")
        assert ink(blurred, 175, 129, 80) == reference
        assert ink(blurred, 178, 96, 80) != ink(empty, 178, 96, 80)
        # Numeric TextField bindings remain in the tab order. The focus
        # outline moves off the string Input and onto Gain without coercion.
        assert edited(200, 91) == blurred(200, 197) == 0x006C65
        assert edited(200, 197) == blurred(200, 91) == 0x748A8C
        assert ink(blurred, 179, 202, 20)
print("Generated Input editing, live echo and numeric TextField focus passed")
