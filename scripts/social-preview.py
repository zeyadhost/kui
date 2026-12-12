#!/usr/bin/env python3
"""Run with Python 3, Pillow and Chrome (set CHROME to override the executable).
Keep kui-website beside kui, or set KUI_WEBSITE to its checkout. The site copy
can build standalone. Run check-social-preview.py with the same Chrome build.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from PIL import Image, PngImagePlugin

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT if (ROOT / "fonts/type.css").exists() else Path(
    os.environ.get("KUI_WEBSITE", ROOT.parent / "kui-website")).resolve()
ASSETS = ROOT / "assets"
CARDS = {"A": "social-preview", "B": "social-preview-light", "C": "social-preview-mark"}

# Freeze the product palette independently of the viewer's theme.
PAGE = """<!doctype html><meta charset="utf-8">
<link rel="stylesheet" href="{fonts}">
<style>
body {{ margin:0; background:#172F33; color:#F6FCFA; font-synthesis:none }}
.B {{ background:#F7FAF9; color:#172F33 }}
.C {{ background:#126864 }}
body > * {{ position:absolute; left:64px; margin:0 }}
#mark {{ top:56px; width:320px; height:128.5px }}
.C #mark {{ left:320px; top:191px; width:640px; height:257px }}
#headline {{ top:248px; font:400 56px/64px Allo; font-variation-settings:"opsz" 32 }}
#label {{ top:416px; color:#DFE9E8; font:400 44px/1 "JetBrains Mono"; letter-spacing:.08em }}
.B #label {{ color:#475F62 }}
#capture {{ left:640px; top:152px; width:576px; height:324px;
            outline:1px solid #BACDCC; outline-offset:-1px }}
</style>
<body class="{variant}">
<img id="mark" src="{mark}" alt="">
{content}
<script>
window.onload = async () => {{
  await document.fonts.ready;
  const data = {{scale: devicePixelRatio, fonts: [...document.fonts]
    .filter(f => f.status === 'loaded').map(f => f.family.replaceAll('"',''))}};
  for (const el of document.querySelectorAll('[id]')) {{
    const s = getComputedStyle(el);
    const {{x,y,width,height}} = el.getBoundingClientRect();
    if (el instanceof HTMLImageElement && !el.naturalWidth) throw Error(el.src);
    data[el.id] = {{box:[x,y,width,height], size:parseFloat(s.fontSize),
      family:s.fontFamily.replaceAll('"',''), weight:s.fontWeight,
      line:parseFloat(s.lineHeight), tracking:parseFloat(s.letterSpacing),
      text:el.innerText}};
  }}
  document.title = JSON.stringify(data);
}};
</script>"""

CONTENT = """<h1 id="headline">Turns prompts<br>into windows.</h1>
<div id="label">RUST X86-64 OS</div>
<img id="capture" src="{capture}" alt="">"""


def render(variant):
    chrome = os.getenv("CHROME") or shutil.which("google-chrome") or shutil.which("chromium") or "chrome"
    theme = "light" if variant == "B" else "dark"
    name = f"kui-wordmark-{theme}.svg"
    mark = ASSETS / name
    if not mark.exists():
        mark = SITE / "assets" / name
    capture = SITE / "captures/desktop.png"
    with Image.open(capture) as src:
        if src.size != (1280, 720):
            raise ValueError("Expected the original 1280x720 desktop capture")
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        page, shot = folder / "card.html", folder / "card.png"
        page.write_text(PAGE.format(
            variant=variant, fonts=(SITE / "fonts/type.css").as_uri(), mark=mark.as_uri(),
            content="" if variant == "C" else CONTENT.format(capture=capture.as_uri())))
        dom = subprocess.check_output([
            chrome, "--headless", "--no-first-run", "--disable-background-networking",
            "--force-device-scale-factor=1", "--window-size=1280,640", "--force-color-profile=srgb",
            f"--user-data-dir={folder / 'profile'}", "--virtual-time-budget=3000",
            "--dump-dom", f"--screenshot={shot}", page.as_uri()
        ], text=True, stderr=subprocess.PIPE)
        title = re.search(r"<title>(.*?)</title>", dom)
        if not title:
            raise RuntimeError("Chrome did not finish loading the artwork and fonts")
        with Image.open(shot) as im:
            return im.convert("RGB"), json.loads(title[1])


if __name__ == "__main__":
    info = PngImagePlugin.PngInfo()
    info.add(b"sRGB", b"\x00")
    for variant, stem in CARDS.items():
        image, _ = render(variant)
        image.save(ASSETS / (stem + ".png"), pnginfo=info, optimize=True)
