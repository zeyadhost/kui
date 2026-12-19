#!/usr/bin/env python3
"""Boot DOOM shareware, prove interactive E1M1 gameplay, clean quit and PCM sound."""
import os
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import tempfile
import time
import wave

viewers = runpy.run_path("scripts/check-viewers.py")
boot = viewers["boot"]
park_pointer = viewers["park_pointer"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/doom-check-tcg" if os.getenv("KUI_TCG") else "build/doom-check").resolve()
out.mkdir(exist_ok=True)
magick = shutil.which("magick") or "convert"

# The Compact DOOM window is sized for an exact 2x 320x200 client.
GAME = (640, 400, 320, 146)
VIEW = (640, 336, 320, 146)
DOOR = (620, 220, 330, 160)
AMMO = (95, 64, 320, 482)
CENTER = (320, 160, 480, 230)


def crop(path, box):
    w, h, x, y = box
    return subprocess.check_output([
        magick, str(path), "-crop", f"{w}x{h}+{x}+{y}", "+repage",
        "-depth", "8", "rgb:-"])


def differing_pixels(a, b, box):
    left = crop(a, box)
    right = crop(b, box)
    assert len(left) == len(right)
    return sum(1 for i in range(0, len(left), 3) if left[i:i+3] != right[i:i+3])


def bright_red(path, box=GAME):
    data = crop(path, box)
    return sum(1 for i in range(0, len(data), 3)
               if data[i] > 140 and data[i+1] < 70 and data[i+2] < 55)


def dark_pixels(path, box=GAME):
    data = crop(path, box)
    return sum(1 for i in range(0, len(data), 3) if max(data[i:i+3]) < 100)


def key_state(rpc, keys, down):
    rpc("input-send-event", events=[
        dict(type="key", data=dict(key=dict(type="qcode", data=k), down=down))
        for k in keys])


def hold(rpc, *keys, ms):
    # send-key queues a delayed release. Explicit transitions keep consecutive
    # holds independent even when a slow guest is still drawing the last frame.
    key_state(rpc, keys, True)
    try:
        time.sleep(ms / 1000)
    finally:
        key_state(rpc, reversed(keys), False)


def mouse_rel(rpc, x=0, y=0):
    events = []
    if x:
        events.append(dict(type="rel", data=dict(axis="x", value=x)))
    if y:
        events.append(dict(type="rel", data=dict(axis="y", value=y)))
    rpc("input-send-event", events=events)


def mouse_button(rpc, button, down):
    rpc("input-send-event", events=[dict(type="btn", data=dict(button=button, down=down))])


def wait_for_level(snap, name):
    # During the melt transition, the title art may still cover parts of the
    # HUD. Require the complete 50-round readout on two consecutive frames.
    previous = None
    for _ in range(10):
        path = snap(name)
        digits = crop(path, AMMO)
        if digits == previous and bright_red(path, AMMO) > 250 and bright_red(path) < 15000:
            return path
        previous = digits
    raise AssertionError("E1M1 HUD did not settle")


def assert_gameplay(start, moved, turned, fired):
    # A title-only run is dominated by the red title artwork and has no status
    # bar.  E1M1 is darker, has bright red HUD digits, and its 3D viewport must
    # respond to held movement keys.  Firing permanently changes the ammo readout.
    assert bright_red(start) < 15000, bright_red(start)
    assert dark_pixels(start) > 100000, dark_pixels(start)
    assert bright_red(start, AMMO) > 250, bright_red(start, AMMO)
    assert differing_pixels(start, moved, VIEW) > 1000
    assert differing_pixels(moved, turned, VIEW) > 1000
    assert differing_pixels(start, fired, AMMO) > 100


def check_audio(path):
    # As in check-hardware, QEMU may leave streaming lengths zero on SIGTERM.
    # Finalize those two fields for playback without touching the captured PCM.
    data = bytearray(path.read_bytes())
    assert data[:4] == b"RIFF" and data[8:16] == b"WAVEfmt " and data[36:40] == b"data"
    assert len(data) >= 44 and (len(data) - 44) % 4 == 0
    for offset, size in ((4, len(data) - 8), (40, len(data) - 44)):
        assert struct.unpack_from("<I", data, offset)[0] in (0, size)
        struct.pack_into("<I", data, offset, size)
    capture = out / "doom.wav"
    capture.write_bytes(data)
    with wave.open(str(capture), "rb") as audio:
        assert (audio.getframerate(), audio.getnchannels(), audio.getsampwidth()) == (48000, 2, 2)
        frames = audio.getnframes()
        assert frames > 48000, frames
        pcm = memoryview(audio.readframes(frames)).cast("h")
    loud = sum(abs(l) > 100 and abs(r) > 100 for l, r in zip(pcm[::2], pcm[1::2]))
    assert loud > 500 and max(pcm) > 1000, loud
    return frames, loud


def check_door(rpc, snap):
    # Follow the pool wall around the barrel, then the angled wall into
    # the door recess. Long holds end at solid geometry, never at a timer
    # chosen for an exact player position. No cheats or guest test hooks.
    hold(rpc, "shift", "up", ms=1750)
    time.sleep(.4)
    hold(rpc, "shift", "down", "dot", ms=1050)
    hall = snap("16-hall")
    hold(rpc, "shift", "up", ms=2200)
    time.sleep(.4)
    hold(rpc, "shift", "dot", ms=1000)
    corner = snap("17-corner")
    assert differing_pixels(hall, corner, VIEW) > 50000

    # TCG and KVM can execute different numbers of tics during one turn.
    # Turn in short steps until Space moves the door while we stand still.
    for step, duration in enumerate((240, 220, 150)):
        hold(rpc, "shift", "right", ms=duration)
        closed = snap(f"18-door-{step}")
        hold(rpc, "spc", ms=130)
        time.sleep(.5)
        opened = snap(f"19-use-{step}")
        if differing_pixels(closed, opened, DOOR) > 20000:
            break
    else:
        raise AssertionError("Space did not open the E1M1 door")
    hold(rpc, "up", ms=850)
    inside = snap("20-through-door")
    assert differing_pixels(opened, inside, VIEW) > 30000


with tempfile.TemporaryDirectory() as folder:
    temp = Path(folder)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    wav = temp / "doom.wav"
    # Keep the launcher's legacy codec present but record only HDA output.
    devices = ("-audiodev", "none,id=legacy", "-device", "AC97,audiodev=legacy",
               "-audiodev", f"wav,id=audio,path={wav},out.frequency=48000",
               "-device", "intel-hda", "-device", "hda-output,audiodev=audio")
    with boot(temp, "doom", delay=.07, captures=out, controls=True,
              devices=devices) as (_, snap, rpc):
        def keys(*codes):
            for code in codes:
                hold(rpc, *code.split("+"), ms=90)
                time.sleep(.09)

        log = (out / "doom.log").read_text()
        assert "HD Audio codec=" in log, log
        park_pointer(rpc)

        # Start menu -> Apps -> DOOM shareware.  The entry itself opens a
        # Terminal and autostarts the same /bin/doom command.
        keys("meta_l", "down", "right", "down")
        snap("00-start-apps")
        keys("ret")
        time.sleep(2.4)
        title = snap("01-title")
        assert bright_red(title) > 30000, bright_red(title)

        previous = title
        for key, stage in (("esc", "02-main-menu"), ("ret", "03-episode-menu"),
                           ("ret", "04-skill-menu")):
            keys(key)
            for _ in range(5):
                current = snap(stage)
                if differing_pixels(previous, current, VIEW) > 15000:
                    break
            else:
                raise AssertionError(f"menu did not advance to {stage}")
            previous = current
        keys("ret")
        time.sleep(1.1)
        start = wait_for_level(snap, "05-e1m1-start")

        hold(rpc, "up", ms=900)
        time.sleep(.35)
        moved = snap("06-moved-forward")
        hold(rpc, "right", ms=650)
        time.sleep(.3)
        turned = snap("07-turned-right")
        hold(rpc, "comma", ms=550)
        time.sleep(.3)
        strafed = snap("07a-strafed-left")
        hold(rpc, "shift", "up", ms=550)
        time.sleep(.3)
        ran = snap("07b-ran-forward")
        hold(rpc, "ctrl", ms=800)
        time.sleep(.35)
        fired = snap("08-fired")

        # Mouse motion is only meaningful while the pointer is over the focused
        # game client.  Settle after the keyboard shot, enter the client, then
        # use a horizontal sweep as a turn input.
        time.sleep(.45)
        before_mouse = snap("08a-before-mouse")
        mouse_rel(rpc, x=550)
        time.sleep(.2)
        mouse_rel(rpc, x=100)
        time.sleep(.55)
        mouse_turned = snap("09-mouse-turned")
        mouse_button(rpc, "left", True)
        time.sleep(.22)
        mouse_button(rpc, "left", False)
        time.sleep(.45)
        mouse_fired = snap("10-mouse-fired")
        assert_gameplay(start, moved, turned, fired)
        assert differing_pixels(turned, strafed, VIEW) > 1000
        assert differing_pixels(strafed, ran, VIEW) > 1000
        assert differing_pixels(before_mouse, mouse_turned, VIEW) > 1000
        assert differing_pixels(mouse_turned, mouse_fired, AMMO) > 100

        keys("esc")
        menu = None
        for _ in range(4):
            time.sleep(.7)
            menu = snap("11-game-menu")
            if bright_red(menu, CENTER) > 1800:
                break
        assert menu is not None and bright_red(menu, CENTER) > 1800, bright_red(menu, CENTER)
        keys(*(["down"] * 5), "ret")
        time.sleep(.7)
        snap("12-quit-confirm")
        keys("y")
        time.sleep(1.2)
        after = snap("13-after-quit")
        terminal_rows = rows(after)
        assert any("kui:/$" in row for row in terminal_rows), terminal_rows
        frame_rows = [row for row in terminal_rows if " frames, " in row]
        fps_rows = [row for row in terminal_rows if " fps" in row]
        assert frame_rows and fps_rows, terminal_rows

        # Relaunch explicitly as a Terminal command to cover the documented CLI path.
        park_pointer(rpc)
        keys(*"doom", "ret")
        time.sleep(2.0)
        relaunched = snap("14-terminal-title")
        assert bright_red(relaunched) > 30000, bright_red(relaunched)
        keys("esc", "ret", "ret", "ret")
        time.sleep(1.2)
        restart = wait_for_level(snap, "15-new-game")
        assert crop(restart, AMMO) == crop(start, AMMO)
        check_door(rpc, snap)
        keys("ctrl+c")
        time.sleep(.8)
        after_cli = snap("21-after-cli-quit")
        assert any("kui:/$" in row for row in rows(after_cli)), rows(after_cli)

    frames, loud = check_audio(wav)
    print("DOOM menu, E1M1 movement, strafe, run, keyboard/mouse firing, door, quit, "
          "Terminal relaunch, Ctrl+C and PCM sound passed "
          f"({frames} frames captured, {loud} loud stereo frames; {frame_rows[0].strip()} / {fps_rows[0].strip()})")
