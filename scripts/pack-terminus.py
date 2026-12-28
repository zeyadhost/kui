"""Extract the printable ASCII cells from Terminus 4.49 (SIL OFL 1.1).
https://deb.debian.org/debian/pool/main/x/xfonts-terminus/xfonts-terminus_4.49.orig.tar.gz
"""
from hashlib import sha256
from pathlib import Path
import sys
import tarfile

source = Path(sys.argv[1])
if sha256(source.read_bytes()).hexdigest() != "d844fa91cf89ef9703cd0441748993f62c14051307843022d1c5e15388a27cff":
    raise ValueError("Expected the Terminus 4.49 source archive")
with tarfile.open(source) as archive:
    for weight, name in (("n", "regular"), ("b", "bold")):
        glyphs = {}
        file = archive.extractfile(f"xfonts-terminus-4.49.orig/ter-u16{weight}.bdf")
        for glyph in file.read().split(b"STARTCHAR ")[1:]:
            code = int(glyph.split(b"ENCODING ")[1].splitlines()[0])
            if 32 <= code <= 126:
                assert b"BBX 8 16 0 -4" in glyph
                rows = glyph.split(b"BITMAP")[1].split(b"ENDCHAR")[0].split()
                assert len(rows) == 16
                glyphs[code] = bytes(255 if int(row, 16) & (128 >> x) else 0
                                     for row in rows for x in range(8))
        atlas = b"".join(glyphs[i] for i in range(32, 127))
        Path(f"assets/fonts/terminus/{name}.atlas").write_bytes(atlas)
