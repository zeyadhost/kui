"""Shared helpers for X11 QEMU screendump assertions."""
import hashlib
import subprocess
import shutil
import time


def pixels(path):
    data = open(path, "rb").read()
    if data.startswith(b"P6"):
        # QEMU 6.2 ignores the PNG format request and writes a binary PPM.
        parts = data.split(None, 4)
        width, height, maximum = int(parts[1]), int(parts[2]), int(parts[3])
        assert maximum == 255
        raw = parts[4]
    else:
        probe = subprocess.check_output([shutil.which("magick") or "convert", str(path), "-depth", "8", "rgb:-"])
        identify = subprocess.check_output([shutil.which("magick") or "convert", str(path), "-format", "%w %h", "info:"]).decode()
        width, height = map(int, identify.split())
        raw = probe
    assert len(raw) >= width * height * 3
    return width, height, raw


def count_box(path, box, predicate):
    x0, y0, x1, y1 = box
    width, height, raw = pixels(path)
    count = 0
    for y in range(max(0, y0), min(height, y1)):
        row = y * width * 3
        for x in range(max(0, x0), min(width, x1)):
            at = row + x * 3
            if predicate(raw[at], raw[at + 1], raw[at + 2]):
                count += 1
    return count


def dark_count(path, box):
    return count_box(path, box, lambda r, g, b: r + g + b < 180)


def color_box(path, target, tolerance=18):
    width, height, raw = pixels(path)
    tr, tg, tb = target
    xs, ys = [], []
    for y in range(height):
        row = y * width * 3
        for x in range(width):
            at = row + x * 3
            if abs(raw[at] - tr) <= tolerance and abs(raw[at + 1] - tg) <= tolerance and abs(raw[at + 2] - tb) <= tolerance:
                xs.append(x)
                ys.append(y)
    if not xs:
        return None
    return min(xs), min(ys), max(xs) + 1, max(ys) + 1, len(xs)


def move_relative(rpc, dx, dy):
    # Reports up to distance two are unaccelerated in kui's PS/2 path.
    while dx or dy:
        events = []
        for _ in range(80):
            if not dx and not dy:
                break
            if dx:
                step = max(-2, min(2, dx))
                events.append(dict(type="rel", data=dict(axis="x", value=step)))
                dx -= step
            if dy:
                step = max(-2, min(2, dy))
                events.append(dict(type="rel", data=dict(axis="y", value=step)))
                dy -= step
        if events:
            rpc("input-send-event", events=events)
            time.sleep(.025)


def button(rpc, down, name="left"):
    rpc("input-send-event", events=[dict(type="btn", data=dict(button=name, down=down))])
    time.sleep(.08)
