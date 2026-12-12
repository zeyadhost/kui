"""Render the kui social preview with Pillow and Chrome (override with CHROME)."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from PIL import Image, PngImagePlugin

ASSETS = Path(__file__).resolve().parents[1] / "assets"
OUTPUT = ASSETS / "social-preview.png"


def render():
    chrome = os.getenv("CHROME") or shutil.which("google-chrome") or shutil.which("chromium") or "chrome"
    mark = (ASSETS / "kui-wordmark-dark.svg").resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        page, shot = folder / "card.html", folder / "card.png"
        page.write_text(f"""<!doctype html>
<style>body {{ margin:0; background:#126864 }}
img {{ position:absolute; left:320px; top:191px; width:640px; height:257px }}</style>
<img src="{mark.as_uri()}" alt="" onload="document.title='ready'">""")
        dom = subprocess.check_output([
            chrome, "--headless", "--no-first-run", "--disable-background-networking",
            "--force-device-scale-factor=1", "--window-size=1280,640", "--force-color-profile=srgb",
            f"--user-data-dir={folder / 'profile'}", "--dump-dom", f"--screenshot={shot}", page.as_uri()
        ], text=True, stderr=subprocess.PIPE)
        if "<title>ready</title>" not in dom:
            raise RuntimeError(f"Chrome could not load {mark}")
        with Image.open(shot) as im:
            return im.convert("RGB")


if __name__ == "__main__":
    info = PngImagePlugin.PngInfo()
    info.add(b"sRGB", b"\x00")
    render().save(OUTPUT, pnginfo=info, optimize=True)
