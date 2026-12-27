#!/usr/bin/env python3
"""QEMU interaction gate for the native OpenUI 3D userspace renderer."""
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/openui-3d").resolve()
out.mkdir(parents=True, exist_ok=True)
MAGICK = "magick" if subprocess.run(["sh", "-c", "command -v magick"], stdout=subprocess.DEVNULL).returncode == 0 else "convert"


def crop(path, geometry="480x270+400+222"):
    return subprocess.check_output([MAGICK, str(path), "-crop", geometry, "+repage", "-depth", "8", "rgb:-"])


def changed(a, b, threshold=20):
    return sum(abs(x-y) > threshold for x, y in zip(a, b))


def send_rel(rpc, x=0, y=0):
    events = []
    if x:
        events.append(dict(type="rel", data=dict(axis="x", value=int(x))))
    if y:
        events.append(dict(type="rel", data=dict(axis="y", value=int(y))))
    if events:
        rpc("input-send-event", events=events)
    time.sleep(.045)


def button(rpc, down):
    rpc("input-send-event", events=[dict(type="btn", data=dict(button="left", down=down))])
    time.sleep(.08)


def move_abs(rpc, x, y):
    # The emulated pointer is relative. Clamp to the top-left first, then move
    # in bounded chunks so the final position is deterministic enough for hit tests.
    for _ in range(9):
        send_rel(rpc, -100, -100)
    x = int(x)
    y = int(y)
    while x > 0:
        step = min(90, x)
        send_rel(rpc, step, 0)
        x -= step
    while y > 0:
        step = min(90, y)
        send_rel(rpc, 0, step)
        y -= step


def click(rpc, x, y):
    move_abs(rpc, x, y)
    button(rpc, True)
    button(rpc, False)


def drag(rpc, x, y, dx, dy):
    move_abs(rpc, x, y)
    button(rpc, True)
    steps = 7
    for _ in range(steps):
        send_rel(rpc, dx / steps, dy / steps)
    button(rpc, False)


def wheel(rpc, direction, steps=1):
    for _ in range(steps):
        rpc("input-send-event", events=[dict(type="btn", data=dict(button=direction, down=True))])
        time.sleep(.05)
        rpc("input-send-event", events=[dict(type="btn", data=dict(button=direction, down=False))])
        time.sleep(.05)


def foreground_pixels(rgb):
    # Count bright scene pixels in the left 3D viewport (excluding HUD/cards).
    count = 0
    for y in range(28, 240):
        row = y * 480 * 3
        for x in range(16, 300):
            i = row + x * 3
            if rgb[i] + rgb[i + 1] + rgb[i + 2] > 180:
                count += 1
    return count


def terminal_text(snap, name):
    return "\n".join(rows(snap(name), shell=True))

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(temp, "openui3d", delay=.11, captures=out, controls=True) as (keys, snap, rpc):
        keys("f3")
        time.sleep(.35)
        keys(*"openui3d", "ret")
        time.sleep(1.4)
        first = crop(snap("01-desk-fan"))
        assert len(set(first[i:i+3] for i in range(0, len(first), 3))) > 45, "desk fan scene did not render distinct colors"
        time.sleep(.8)
        second = crop(snap("02-animated"))
        assert changed(first, second) > 2400, "spin/flow animation did not change enough pixels"

        drag(rpc, 600, 335, 95, 24)
        time.sleep(.35)
        orbited = crop(snap("03-orbit"))
        assert changed(second, orbited) > 1800, "mouse drag did not orbit the scene"

        # Pause animation so mouse-wheel zoom changes are isolated from rotor spin.
        keys("spc")
        time.sleep(.25)
        before_wheel = crop(snap("03b-paused-before-wheel"))
        wheel(rpc, "wheel-up", 5)
        time.sleep(.35)
        zoomed_in = crop(snap("03c-wheel-zoom-in"))
        assert changed(before_wheel, zoomed_in) > 2500, "mouse wheel-up did not zoom in"
        wheel(rpc, "wheel-down", 8)
        time.sleep(.35)
        zoomed_out = crop(snap("03d-wheel-zoom-out"))
        assert changed(zoomed_in, zoomed_out) > 2500, "mouse wheel-down did not zoom out"
        assert foreground_pixels(zoomed_in) > foreground_pixels(zoomed_out) + 1200, (
            f"wheel direction mismatch: in={foreground_pixels(zoomed_in)} out={foreground_pixels(zoomed_out)}"
        )
        keys("spc")
        time.sleep(.2)
        orbited = zoomed_out

        # The second slider is Explode assembly. Dragging near the right side
        # visibly separates the desk-fan groups through the scene program binding.
        click(rpc, 862, 288)
        time.sleep(.45)
        exploded = crop(snap("04-explode-slider"))
        assert changed(orbited, exploded) > 1400, "explode slider did not alter geometry"

        click(rpc, 744, 345)
        time.sleep(.35)
        wired = crop(snap("05-wire-toggle"))
        assert changed(exploded, wired) > 1000, "wireframe toggle did not alter shading"

        click(rpc, 616, 335)
        time.sleep(.3)
        clicked = crop(snap("06-click-part"))
        assert changed(wired, clicked) > 120, "part click did not produce visible feedback"

        # Keyboard focus: the third interactive control is Figure tilt. Enter/Tab
        # navigation is kernel-delivered to the surface, and Right changes the bound variable.
        keys("tab", "tab", "tab", "right")
        time.sleep(.35)
        focused = crop(snap("06b-keyboard-focus"))
        assert changed(clicked, focused) > 350, "keyboard focus/arrow control did not alter the scene"
        clicked = focused

        keys("n")
        time.sleep(.55)
        heat = crop(snap("07-heat-pump"))
        assert changed(clicked, heat) > 10000, "heat-pump scene did not load"
        keys("n")
        time.sleep(.55)
        primitives = crop(snap("08-primitives"))
        assert changed(heat, primitives) > 8000, "primitive stress scene did not load"

        keys("q")
        time.sleep(.75)
        text = terminal_text(snap, "09-clean-exit")
        assert "openui3d CPU" in text and "FPS" in text, text
        assert "/bin/sh exited" not in text, text
        (out / "terminal-exit.txt").write_text(text)

        # The same launcher registration is exposed in the dock and Start > Apps.
        click(rpc, 48, 350)
        time.sleep(1.8)
        relaunched = crop(snap("10-launcher-reopen"))
        assert len(set(relaunched[i:i+3] for i in range(0, len(relaunched), 3))) > 45, "launcher did not reopen OpenUI 3D"
        keys("q")
        time.sleep(.5)
        terminal_text(snap, "11-returned")

print("OpenUI 3D QEMU launch, animation, orbit, wheel zoom, controls, picking, keyboard focus, scenes, launcher and clean exit passed")
