"""Exercise streamed OpenUI states in the default 1280x720 Compact guest."""
import runpy
import shutil
import socket
import subprocess
import tempfile
import time
from pathlib import Path

from compact_pixels import colour, contrast, icon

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


TEXT = {colour("ink"), colour("secondary")}


def ink(pixel, x, y, width):
    return {(i, j) for i in range(width) for j in range(16)
            if pixel(x+i, y+j) in TEXT}


# A cut-off tail and a recoverable bad statement must both keep the window.
for case, bad in [("truncated", 'bad = Text("cut'), ("recovered", "bad = Mystery()")]:
    with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as uart:
        temp = Path(folder)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        with boot(temp, case, captures=out, manual_bridge=True) as (keys, snap):
            uart.connect(str(temp / "uart"))

            def chunks(lines):
                wire = ("\n".join(lines) + "\n").encode()
                for i in range(0, len(wire), 13):
                    uart.sendall(wire[i:i+13])
                    time.sleep(.02)

            chunks(["KUI_SYNCED:1", "KUI_PONG", "KUI_BEGIN",
                    'OUI:root = Window("Partial", 440, 260, [first, later])',
                    'OUI:first = Text("Already here")'])
            before = capture(case + "-before")
            lines = ["OUI:" + bad]
            if case == "recovered":
                # A value call inside a Query fallback must render exactly
                # like the first, literal row even after a rejected statement.
                lines.append('OUI:later = Text(Query("missing", {}, @Join(["Already", @Lower("HERE")], " ")))')
            chunks(lines + ["KUI_END"])
            after = capture(case + "-after")
            first = ink(before, 176, 96, 100)
            assert first and ink(after, 176, 96, 100) == first
            if case == "recovered":
                assert not ink(before, 176, 120, 100)
                assert ink(after, 176, 120, 100) == first
            # Helvetica "Error:" and the space before each distinct message.
            # A separate diagnostic appears in the body above its status.
            status = ink(after, 170, 294, 34)
            assert status and status == ink(after, 874, 292, 34)
            assert status != ink(before, 170, 294, 34)
            assert any(after(x, y) == colour("ink") for x in range(176, 576)
                       for y in range(257, 273))


# A retained preview cannot execute its Canvas or activate a previously
# focused button. Drive a module whose only effect is a solid red block.
with tempfile.TemporaryDirectory() as folder, socket.socket(socket.AF_UNIX) as uart:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "inert", captures=out, manual_bridge=True) as (keys, snap):
        uart.connect(str(temp / "uart"))
        uart.sendall(b'KUI_SYNCED:1\nKUI_PONG\nKUI_BEGIN\n'
                     b'OUI:root = KernelPatch([shader], "Install test canvas")\n'
                     b'OUI:shader = KernelModule("test", "canvas", "clear(16711680);")\nKUI_END\n')
        # Install the module through native approval before a second reply
        # references it. Pending declarations cannot drive a live Canvas.
        snap("canvas-review")
        keys("ret")
        uart.sendall(b'KUI_BEGIN\n'
                     b'OUI:root = Window("Partial",440,260,[Canvas("test",160,64),Button("Close",@CloseWindow())])\n')
        active = capture("canvas-active")
        assert active(330, 105) == 0xff0000
        keys("tab")
        uart.sendall(b'KUI_ERR:Incomplete response\nKUI_END\n')
        keys("ret")
        inactive = capture("canvas-inactive")
        assert inactive(330, 105) == colour("plot")
        status = ink(inactive, 170, 294, 34)
        assert status and status == ink(inactive, 874, 292, 34)
        print("Failed preview retained, Canvas stopped, focused Close revoked")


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
        # Compare Monitor output with the same text drawn as a comment.
        # Leading comments affect byte offsets even before the first statement.
        send("KUI_BEGIN")
        send("OUI:# leading comment")
        send("OUI://unknown-component @byte 47")
        send("OUI:bad = Mystery()")
        rejected = capture("before-incomplete")
        send("KUI_ERR:Incomplete response")
        send("KUI_END")
        diagnostic = capture("diagnostic")
        # The two slashes occupy 16 px. The last row is two lines below.
        expected = {(x, y) for x in range(26 * 8) for y in range(16)
                    if diagnostic(890+x, 72+y) == colour("secondary")}
        actual = {(x, y) for x in range(26 * 8) for y in range(16)
                  if diagnostic(874+x, 104+y) == colour("secondary")}
        assert expected and expected == actual, "Monitor must show unknown-component @byte 47"
        status = ink(rejected, 874, 292, 218)
        assert status and status == ink(diagnostic, 874, 292, 218)

        # Render the exact expected status through the same Monitor, then
        # compare it to the status of a reply that never produced a tree.
        send("KUI_BEGIN")
        send("KUI_ERR:no-root @byte 8: entry does not render")
        send("KUI_END")
        reference = capture("missing-reference")
        send("KUI_BEGIN")
        send("OUI:# note")
        send("OUI: root = missing")
        send("KUI_END")
        missing = capture("missing-root")
        status = ink(missing, 874, 292, 212)
        assert status and status == ink(reference, 874, 292, 212)
        # Leading comments must also count against the whole stream budget.
        send("KUI_BEGIN")
        send("KUI_ERR:budget-exceeded @byte 32768: source too large")
        send("KUI_END")
        budget = capture("budget-reference")
        send("KUI_BEGIN")
        for _ in range(16):
            send("OUI:#" + "x" * 2046)  # 2,048 bytes including the newline
        send('OUI:root = Window("Over limit",440,260,[])')
        # A 32 KiB wire message takes many frames to drain on a slow UART.
        # Wait for the guest to process the tail instead of racing a screenshot.
        send("KUI_ERR:End of budget fixture")
        send("KUI_END")
        deadline = time.monotonic() + 40
        while b"[AI ERR] End of budget fixture" not in (out / "generated.log").read_bytes():
            if time.monotonic() >= deadline:
                raise AssertionError("guest did not drain the budget fixture")
            time.sleep(.1)
        limited = capture("source-limit")
        status = ink(limited, 874, 292, 240)
        assert status and status == ink(budget, 874, 292, 240)
        send("KUI_BEGIN")
        waiting = capture("loading")
        assert ink(waiting, 176, 100, 112) and ink(waiting, 170, 158, 80)
        # Helvetica U+2026 has three dots on a four-pixel pitch in each string.
        for x, y in [(268, 100), (226, 158)]:
            assert {i for i, j in ink(waiting, x, y, 12)} == {0, 4, 8}
        # No Save button in the right half of the loading window.
        assert all(waiting(x, y) == colour("face") for x in range(430, 680)
                   for y in range(93, 147))
        for line in source.splitlines():
            send("OUI:" + line)
        send("KUI_END")
        ready = capture("generated")
        # With and without column headers, the same 'No rows' fits on one line.
        empty = ink(ready, 746, 122, 96)
        assert empty and empty == ink(ready, 746, 156, 96)
        for i in range(96):
            for j in range(16):
                expected = colour("secondary" if (i, j) in empty else "field")
                assert ready(746+i, 122+j) == ready(746+i, 156+j) == expected, (i, j)
        # Five data lines and the omitted count. The sixth text line ends in
        # three separated dots before the next child's error bar and icon.
        for i in range(6):
            assert ink(ready, 746, 210 + i*20, 96)
        assert {x for x, y in ink(ready, 785, 420, 16)} == {0, 4, 8}
        assert all(ready(x, 460) == colour("bright") for x in range(739, 742))
        icon(ready, 746, 452, 38, colour("face"))
        # Raised Save has a full 88 px top edge. The right ring owns the corner.
        assert all(ready(x, 504) == colour("highlight") for x in range(1038, 1125))
        assert ready(1125, 504) == colour("edge") and ink(ready, 1042, 508, 80)
        send("KUI_BEGIN")
        send('OUI:root = Window("Status", 440, 280, [ok, warn])')
        send('OUI:ok = Callout("success", "Saved", "Stored on disk.")')
        send('OUI:warn = Callout("warning", "Low space", "Remove a saved tool.")')
        send("KUI_END")
        status = capture("status")
        # SE98 slots in origins.tsv, with the error callout still visible behind Status.
        for name, slot, x, y in [("success", 36, 177, 97),
                                 ("warning", 37, 177, 153),
                                 ("error", 38, 739, 445)]:
            fg, bg = status(x, y), status(x+3, y)
            assert (fg, bg) == (colour("bright"), colour("face")), (name, hex(fg), hex(bg))
            assert all(status(x+i, y+j) == fg for j in range(46) for i in range(3))
            assert status(x-1, y+10) == colour("shadow") and status(x+3, y+10) == bg
            icon(status, x+7, y+7, slot, bg)
            assert ink(status, x+29, y+7, 88) and ink(status, x+29, y+23, 88)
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
        assert ink(empty, 183, 100, 80) and not ink(empty, 176, 128, 80)
        keys("tab", "a", "c", "left", "b")
        edited = capture("input-edited")
        reference = ink(edited, 176, 152, 80)
        assert reference and ink(edited, 176, 128, 80) == reference
        keys("tab")
        blurred = capture("input-blurred")
        assert ink(blurred, 176, 128, 80) == reference
        assert ink(blurred, 183, 100, 80) != ink(empty, 183, 100, 80)
        # Numeric TextField bindings remain in the tab order. The focus
        # outline moves off the string Input and onto Gain without coercion.
        assert edited(200, 97) == blurred(200, 197) == colour("bright")
        assert edited(200, 197) == blurred(200, 97) == colour("edge")
        assert ink(blurred, 183, 200, 20)
print("Generated Input editing, live echo and numeric TextField focus passed")
