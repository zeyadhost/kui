"""Compare QEMU pixels with the checked-in 16 px masks and Compact tokens."""
import re
from pathlib import Path

_source = Path("kernel/src/gfx/icons/carbon.rs").read_text()
_tokens = Path("DESIGN.md").read_text().split("---")[1]


def colour(name):
    return int(re.search(rf'^  {name}: "#([0-9A-F]{{6}})"$', _tokens, re.MULTILINE)[1], 16)


def symbol(pixel, x, y, name, ink, padding=0):
    rows = re.search(rf"IconKind::{name} => &\[([^]]+)\]", _source)[1]
    mask = [int(word, 16) for word in rows.split(",") if word.strip()]
    assert len(mask) == 16
    for j in range(-padding, 16+padding):
        for i in range(16):
            expected = 0 <= j < 16 and bool(mask[j] & (1 << i))
            assert (pixel(x+i, y+j) == ink) == expected, (name, i, j)


def contrast(a, b):
    def linear(value):
        v = value / 255
        return v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4

    def luminance(c):
        return sum(k * linear((c >> shift) & 255)
                   for k, shift in zip((.2126, .7152, .0722), (16, 8, 0)))

    dark, light = sorted((luminance(a), luminance(b)))
    return (light + .05) / (dark + .05)
