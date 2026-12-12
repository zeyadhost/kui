"""Check the shipped PNG with Pillow and the same Chrome build as the renderer."""
from pathlib import Path
import runpy

from PIL import Image, ImageChops, ImageColor

FIELD = ImageColor.getrgb("#126864")
INK = ImageColor.getrgb("#F6FCFA")


def luminance(color):
    def linear(c):
        return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
    return sum(w * linear(c / 255) for w, c in zip((.2126, .7152, .0722), color))


def check():
    build = runpy.run_path(str(Path(__file__).with_name("social-preview.py")))
    path = Path(__file__).resolve().parents[1] / "assets/social-preview.png"
    size = path.stat().st_size
    assert size <= 900_000, size
    with Image.open(path) as im:
        assert im.format == "PNG" and im.size == (1280, 640), (im.format, im.size)
        assert im.mode == "RGB" and "transparency" not in im.info and "srgb" in im.info
        bounds = ImageChops.difference(im, Image.new("RGB", im.size, FIELD)).getbbox()
        assert bounds, "Missing wordmark"
        left, top, right, bottom = bounds
        margins = left, top, im.width - right, im.height - bottom
        assert min(margins) >= 64, margins
        assert (right - left, bottom - top) == (640, 257), bounds
        assert abs((left + right) / 2 - im.width / 2) <= 1, bounds
        assert abs((top + bottom) / 2 - im.height / 2) <= 1, bounds
        assert im.getpixel((0, 0)) == FIELD
        assert any(pixel == INK for _, pixel in im.getcolors(im.width * im.height)), "Missing ink"
        contrast = (luminance(INK) + .05) / (luminance(FIELD) + .05)
        assert round(contrast, 2) == 6.34, contrast
        assert not ImageChops.difference(im, build["render"]()).getbbox(), "PNG differs from SVG render"
        print(f"{path.name}  {im.width}x{im.height} RGB sRGB  {size:,} B  "
              f"bounds {bounds}  margins {margins}  contrast {contrast:.2f}:1")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable verification")
    check()
