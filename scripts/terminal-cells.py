import shutil
import subprocess
from pathlib import Path

# Match grayscale terminal cells by their ink masks. The threshold varies
# slightly across prompt, stdout and stderr colors.
atlas = Path("assets/fonts/terminus/regular.atlas").read_bytes()

def mask(data, cutoff):
    return int.from_bytes(bytes(1 if v > cutoff else 0 for v in data), "big")

chars = {mask(atlas[i:i+128], cutoff): chr(32+i//128)
         for i in range(0, len(atlas), 128) for cutoff in range(70, 126, 5)}

def rows(image, width=304, *, shell=None, height=360):
    # The Compact shell uses 17 px lines. Full-screen VT clients use 18 px.
    pixels = subprocess.check_output([shutil.which("magick") or "convert", str(image), "-crop", f"{width}x{height}+312+171",
                                      "+repage", "-depth", "8", "gray:-"])
    def cell(x, y):
        data = b"".join(pixels[i:i+8] for i in range(y*width+x, (y+16)*width+x, width))
        bits = mask(data, 90)
        # Compact's 8x15 block cursor leaves the first scanline dark. Its
        # inverted glyph has a dimmer background than a VT reverse-video row.
        if max(data[:8]) < 25 and min(data[8:16]) > 150:
            bits = mask(data[8:], 110) ^ int.from_bytes(bytes([1]) * 120, "big")
        elif bits.bit_count() > 64:  # inverse video on the selected row
            bits = mask(data, 159) ^ int.from_bytes(bytes([1]) * 128, "big")
        best = min(chars, key=lambda m: (m ^ bits).bit_count())
        return chars[best] if (best ^ bits).bit_count() <= 3 else "?"
    def lines(pitch):
        return ["".join(cell(x, y) for x in range(0, width, 8)).rstrip()
                for y in range(0, height - 15, pitch)]

    if shell is not None:
        return lines(17 if shell else 18)
    # A single session can switch between the shell and a full-screen VT.
    # Choose one grid for the entire frame, independent of the expected text.
    def recognized(rows):
        return sum(ch not in " ?" for row in rows for ch in row)
    return max((lines(17), lines(18)), key=recognized)
