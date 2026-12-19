"""Generate the terminal atlas with Pillow 13.0.0 and FreeType 2.14.3.
Source: https://raw.githubusercontent.com/JetBrains/JetBrainsMono/v2.304/fonts/ttf/JetBrainsMono-Regular.ttf
"""
import sys
from hashlib import sha256
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

source = Path(sys.argv[1])
if sha256(source.read_bytes()).hexdigest() != "a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f":
    raise ValueError("Expected JetBrains Mono Regular 2.304")
face = ImageFont.truetype(source, 13, layout_engine=ImageFont.Layout.BASIC)
atlas = bytearray()
for code in range(32, 127):
    cell = Image.new("L", (12, 20))
    ImageDraw.Draw(cell).text((2, 15), chr(code), fill=255, font=face, anchor="ls")
    glyph = cell.crop((2, 2, 10, 18))
    if sum(cell.tobytes()) != sum(glyph.tobytes()):
        raise ValueError(f"Clipped glyph {chr(code)}")
    atlas.extend(glyph.tobytes())
Path("assets/fonts/terminal/regular.atlas").write_bytes(atlas)
