"""Hardware integration test. Software Vulkan/GLES must not pass this gate."""
import os
import runpy
import shutil
import struct
import subprocess
import tempfile
import time
from pathlib import Path

from gpu_device import device

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/gpu").resolve()
out.mkdir(parents=True, exist_ok=True)


def composition(mem):
    # Non-workgroup-aligned size, occlusion and a layer at the bottom right.
    w, h = 83, 47
    expect = list(range(w*h))
    data = [w, h, 3] + [0]*509 + expect
    for i, (x, y, width, height) in enumerate(((4, 3, 48, 29), (27, 21, 56, 26), (37, 36, 1, 1))):
        data[4+i*5:9+i*5] = [x, y, width, height, len(data)]
        for row in range(y, y+height):
            for col in range(x, x+width):
                expect[row*w+col] = len(data)+0x110000*(i+1)
                data.append(expect[row*w+col])

    def request(seq, valid):
        struct.pack_into(f"<{len(data)}I", mem, 4096, *data)
        struct.pack_into("<II", mem, 12, 1, len(data))
        struct.pack_into("<I", mem, 4, seq)
        start = time.monotonic()
        while struct.unpack_from("<I", mem, 8)[0] != seq:
            assert time.monotonic() - start < 3
            time.sleep(.001)
        assert struct.unpack_from("<I", mem, 20)[0] == valid

        if valid:
            assert list(struct.unpack_from(f"<{w*h}I", mem, 24 << 20)) == expect

    request(90000, True)
    # Mesh draws reuse the result slot. An unchanged desktop must still return
    # the complete original, even if the previous contents were overwritten.
    mem[24 << 20:(24 << 20) + w*h*4] = bytes(w*h*4)
    request(90001, True)
    # Two disjoint changes, including a partial tile at the lower right.
    data[512] = expect[0] = 0x123456
    # The second layer reaches the edge. The last layer is a single interior pixel.
    data[data[13] + 56 * 26 - 1] = expect[-1] = 0xABCDEF
    request(90002, True)
    offset = data[8]
    data[8] = len(data)-1
    request(90003, False)
    data[8] = offset
    request(90004, True)
    # Empty layer list, same pixel count but different shape, then a resize.
    for w, h in ((47, 83), (1, 1), (64, 16)):
        expect = [0x123456] * (w*h)
        data = [w, h, 0] + [0]*509 + expect
        request(90004 + w, True)


def frame(snap, name):
    image = snap(name)
    pixels = subprocess.check_output([shutil.which("magick") or "convert", str(image), "-crop", "480x264+400+214",
                                      "-depth", "8", "gray:-"])
    assert sum(p < 4 for p in pixels) > 85000, image
    assert sum(p > 55 for p in pixels) > 1000, image
    return pixels


def rotated(first, second):
    assert sum(abs(a-b) > 30 for a, b in zip(first, second)) > 1500


def terminal(snap, name, expected):
    text = "\n".join(rows(snap(name)))
    # Keep both the attribution and rate visible in the default terminal.
    assert any(line.startswith("kui demo / ") and line.endswith(" FPS")
               for line in text.splitlines()), text
    for marker in expected:
        assert marker in text, text
    print(text.strip())


with tempfile.TemporaryDirectory() as folder, (out/"renderer.log").open("w") as log:
    temp = Path(folder)
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with device(log) as (extra, mem, renderer):
        composition(mem)
        observe = None
        if os.getenv("KUI_GPU_PROFILE") == "1":
            from gpu_profile import capture
            from gpu_profile import report as profile_report
            observe = capture(renderer, out)
        with boot(temp, "desktop", devices=extra, delay=.13, captures=out, observe=observe) as (keys, snap):
            keys("f3", *"glmark2", "ret")
            time.sleep(.6)
            a = frame(snap, "horse-array")
            time.sleep(1)
            rotated(a, frame(snap, "horse-profile"))
            time.sleep(4)
            frame(snap, "horse-buffer")
            time.sleep(4.4)
            terminal(snap, "results", ["horse GLES array", "horse GLES VBO"])
            report = (out/"renderer.log").read_text()
            print(report)
            for op in (2, 3, 4):
                assert f"operation {op} (480x270, count 21516)" in report
            keys(*"horse", "ret")
            time.sleep(.7)
            frame(snap, "interactive")
            renderer.terminate()
            renderer.wait(3)
            time.sleep(1.5)
            a = frame(snap, "software")
            time.sleep(.7)
            rotated(a, frame(snap, "software-next"))
            keys("q")
            time.sleep(.6)
            terminal(snap, "recovered", ["horse CPU", "GPU unavailable"])
            serial = (out/"desktop.log").read_text()
            assert "Vulkan composed" in serial and "renderer timed out" in serial
    with boot(temp, "offline", delay=.13, captures=out) as (keys, snap):
        keys("f3", *"glmark2", "spc", *"cat", "ret")
        time.sleep(.7)
        frame(snap, "cat")
        time.sleep(4.6)
        terminal(snap, "offline-results", ["cat CPU", "GPU unavailable"])
if observe:
    profile_report(out)
print("GPU composition, glmark2, renderer loss and standalone CPU rendering passed")
