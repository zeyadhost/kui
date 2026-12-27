"""Compare QEMU pixels with the checked-in native sprites and Compact tokens."""
import re
from functools import cache
from pathlib import Path

_tokens = Path("DESIGN.md").read_text().split("---")[1]


def colour(name):
    return int(re.search(rf'^  {name}: "#([0-9A-F]{{6}})"$', _tokens, re.MULTILINE)[1], 16)


@cache
def sprites():
    blob = Path("build/iso_root/boot/se98.rgba").read_bytes()
    assert blob[:8] == b"KUIICON1" and len(blob) == 8 + 65 * (256 + 1024) * 4
    return blob[8:]


def icon(pixel, x, y, slot, background, size=16):
    assert size in (16, 32) and 0 <= slot < 65
    data = sprites()
    start = ((65 * 256 if size == 32 else 0) + slot * size * size) * 4
    for i in range(size * size):
        offset = start + i * 4
        red, green, blue, alpha = data[offset:offset+4]
        underlay = background(i%size, i//size) if callable(background) else background
        expected = underlay
        if alpha:
            expected = 0
            for shift, channel in ((16, red), (8, green), (0, blue)):
                under = (underlay >> shift) & 255
                value = channel if alpha == 255 else (
                    channel * alpha + under * (255-alpha) + 128) >> 8
                expected |= value << shift
        actual = pixel(x+i%size, y+i//size)
        assert actual == expected, (slot, x+i%size, y+i//size, hex(actual), hex(expected))


def contrast(a, b):
    def linear(value):
        v = value / 255
        return v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4

    def luminance(c):
        return sum(k * linear((c >> shift) & 255)
                   for k, shift in zip((.2126, .7152, .0722), (16, 8, 0)))

    dark, light = sorted((luminance(a), luminance(b)))
    return (light + .05) / (dark + .05)
