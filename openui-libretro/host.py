"""A libretro frontend for the OpenUI core. Only the Python standard library."""
import argparse
import ctypes as c
import hashlib
import os
from pathlib import Path
import struct
import sys
import zlib


class Info(c.Structure):
    _fields_ = [("name", c.c_char_p), ("version", c.c_char_p), ("extensions", c.c_char_p),
                ("fullpath", c.c_bool), ("block_extract", c.c_bool)]


class Game(c.Structure):
    _fields_ = [("path", c.c_char_p), ("data", c.c_void_p), ("size", c.c_size_t), ("meta", c.c_char_p)]


class AV(c.Structure):
    _fields_ = [("width", c.c_uint), ("height", c.c_uint), ("max_width", c.c_uint),
                ("max_height", c.c_uint), ("aspect", c.c_float),
                ("fps", c.c_double), ("sample_rate", c.c_double)]


Keyboard = c.CFUNCTYPE(None, c.c_bool, c.c_uint, c.c_uint32, c.c_uint16)


def save_png(path, rgb):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    rows = b"".join(b"\0" + rgb[i:i + 1920] for i in range(0, len(rgb), 1920))
    header = struct.pack(">IIBBBBB", 640, 480, 8, 2, 0, 0, 0)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                     + chunk(b"IDAT", zlib.compress(rows, 2)) + chunk(b"IEND", b""))


# Raw RGB digests, independent of PNG compression and native XRGB byte order.
# The sample exercises both TextField and Input, actions and the scrolled view.
GOLDENS = {
    0: ("initial", "83a1b917ede7d7ab9631f0efdbf0f83cfe566e6e57a893a343f3125539762682"),
    1: ("edited drill", "4f69bae87d659842dab85130c8abfaf73c44976d55fd9113c839a24bc90473be"),
    3: ("@Set to 5", "4c71e7d4f50ef6f818fc885810c935bc6995eb38e26c587e1ed29fe7e7f391ec"),
    6: ("@Run and count 1", "16a816f8814534421e8192c31d9e8668636dbc9668ad38147ca4a2f5b4f5c63d"),
    8: ("@Reset fields", "e02d3ed764852b14eb3bef7f535a84634dfbc9f1071f31f49b55263c83851498"),
    10: ("edited notes", "dbbb29fc64016a844856fe9df9b5db2a66db7080f28da5d6c7f986d2375843a1"),
    12: ("scrolled echo", "1b2903daea2c80d440dd2e5a12b8c79c6589705c9c74a0ecd569f08040e138fa"),
}


def verify(hashes):
    for index, (scenario, expected) in GOLDENS.items():
        if hashes[index] != expected:
            raise AssertionError(f"frame {index} ({scenario}) got {hashes[index]}, expected {expected}")
    if hashes[3] != hashes[4] or hashes[13] != hashes[0]:
        raise AssertionError("held A repeated or retro_reset did not restore the first frame")
    print("Golden RGB, keyboard, RetroPad, local actions, scrolling and reset passed")


def run(core, content, out, frames, check):
    lib = c.CDLL(str(core.resolve()))
    callbacks = []
    keyboard = None
    delivered = []
    polls = audio = 0
    pixel_format = None
    out.mkdir(parents=True, exist_ok=True)

    def api(name, result=None, *args):
        fn = getattr(lib, "retro_" + name)
        fn.argtypes, fn.restype = args, result
        return fn

    def register(name, callback, result, *args):
        signature = c.CFUNCTYPE(result, *args)
        callbacks.append(signature(callback))  # keep trampolines alive until deinit
        api("set_" + name, None, signature)(callbacks[-1])

    def environment(command, data):
        nonlocal keyboard, pixel_format
        if command == 10:
            pixel_format = c.c_int.from_address(data).value
            return pixel_format == 1
        if command == 12:
            keyboard = Keyboard(c.c_void_p.from_address(data).value)
            return True
        return False

    def video(data, width, height, pitch):
        delivered.append((width, height, pitch, c.string_at(data, pitch * height) if data else None))

    def batch(data, count):
        nonlocal audio
        audio += count
        return count

    def poll():
        nonlocal polls
        polls += 1
        if check:
            # Deliver UTF-32 during input_poll, as a real frontend can.
            for letter in {1: "!", 10: "Clean landing"}.get(i, ""):
                keyboard(True, 0, ord(letter), 0)
            if i == 8:
                keyboard(True, 13, 0, 0)
                keyboard(False, 13, 0, 0)

    def state(port, device, index, button):
        # Down, A, held A, Down, A, Down, Enter via keyboard, Down, L and R.
        presses = {2: 5, 3: 8, 4: 8, 5: 5, 6: 8, 7: 5, 9: 5, 11: 10, 12: 11}
        return int(check and (port, device, index, button) == (0, 1, 0, presses.get(i)))

    if api("api_version", c.c_uint)() != 1:
        raise RuntimeError("expected libretro API 1")
    info, av = Info(), AV()
    api("get_system_info", None, c.POINTER(Info))(info)
    if not info.fullpath or info.extensions != b"oui":
        raise RuntimeError("expected full-path .oui content")
    register("environment", environment, c.c_bool, c.c_uint, c.c_void_p)
    register("video_refresh", video, None, c.c_void_p, c.c_uint, c.c_uint, c.c_size_t)
    register("audio_sample", lambda left, right: None, None, c.c_int16, c.c_int16)
    register("audio_sample_batch", batch, c.c_size_t, c.c_void_p, c.c_size_t)
    register("input_poll", poll, None)
    register("input_state", state, c.c_int16, c.c_uint, c.c_uint, c.c_uint, c.c_uint)
    api("init")()
    game = Game(os.fsencode(content.resolve()), None, 0, None)
    loaded = False
    try:
        loaded = api("load_game", c.c_bool, c.POINTER(Game))(game)
        if not loaded:
            raise RuntimeError(f"could not load {content}")
        api("get_system_av_info", None, c.POINTER(AV))(av)
        if (av.width, av.height, av.fps, av.sample_rate, pixel_format) != (640, 480, 60, 48000, 1):
            raise RuntimeError("incorrect AV geometry, timing or pixel format")
        hashes = []
        for i in range(frames):
            if check and i == 13:
                api("reset")()
            api("run")()
            if len(delivered) != 1 or polls != i + 1 or audio != 800 * (i + 1):
                raise RuntimeError(f"callback count mismatch at frame {i}")
            width, height, pitch, pixels = delivered.pop()
            if (width, height, pitch) != (640, 480, 2560) or not pixels:
                raise RuntimeError("expected one packed XRGB8888 frame")
            rgb = bytearray(640 * 480 * 3)
            offsets = (2, 1, 0) if sys.byteorder == "little" else (1, 2, 3)
            for channel, offset in enumerate(offsets):
                rgb[channel::3] = pixels[offset::4]
            save_png(out / f"frame-{i:03}.png", rgb)
            if check:
                hashes.append(hashlib.sha256(rgb).hexdigest())
        if check:
            verify(hashes)
        print(f"{frames} frames in {out}")
    finally:
        if loaded:
            api("unload_game")()
        api("deinit")()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("core", type=Path, help="core library or its Cargo output directory")
    parser.add_argument("content", type=Path, nargs="?", default=Path(__file__).with_name("practice.oui"))
    parser.add_argument("--out", type=Path, default=Path("build/libretro"))
    parser.add_argument("--frames", type=int, default=1)
    parser.add_argument("--check", action="store_true", help="exercise the sample over 14 frames")
    args = parser.parse_args()
    if args.frames < 1:
        parser.error("--frames must be positive")
    if args.core.is_dir():
        library = {"darwin": "libopenui_libretro.dylib", "win32": "openui_libretro.dll"}
        args.core /= library.get(sys.platform, "libopenui_libretro.so")
    run(args.core, args.content, args.out, 14 if args.check else args.frames, args.check)
