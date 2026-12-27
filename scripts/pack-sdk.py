"""Pack read-only musl and TCC development files as one boot module."""
import base64
import re
import struct
import sys
from pathlib import Path

from glmark_mesh import mesh

tools = Path("build/tools")
sdk = tools / "sdk"
tcc = tools / "tcc-0.9.27"
with Path(sys.argv[1]).open("wb") as out:
    def emit(name, data):
        path = name.encode()
        out.write(struct.pack("<HI", len(path), len(data)))
        out.write(path)
        out.write(data)

    for root, dest in [(sdk / "include", "/usr/include"), (sdk / "lib", "/usr/lib64"),
                       (tcc / "include", "/usr/lib/tcc/include")]:
        for f in sorted(root.rglob("*")):
            if not f.is_file() or f.suffix not in (".h", ".a", ".o"):
                continue
            data = f.read_bytes()
            if f.name == "alltypes.h":
                # TinyCC 0.9.27 provides va_list via stdarg.h instead of a builtin.
                data = (b"#if defined(__TINYC__) && (defined(__NEED_va_list) || "
                        b"defined(__NEED___isoc_va_list))\n#include <stdarg.h>\n"
                        b"#define __DEFINED_va_list\n#define __builtin_va_list va_list\n#endif\n" + data)
            emit(f"{dest}/{f.relative_to(root)}", data)
    pem = (tools / "cacert-2026-12-03.pem").read_bytes()
    certs = re.findall(rb"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", pem, re.DOTALL)
    roots = [base64.b64decode(cert) for cert in certs]
    assert 100 < len(roots) < 256
    emit("/usr/share/roots.der", b"".join(struct.pack("<H", len(der)) + der for der in roots))
    emit("/usr/lib/tcc/libtcc1.a", (tcc / "libtcc1.a").read_bytes())
    font = Path("kernel/src/gfx/font.rs").read_text().split("const FONT_8X16:", 1)[1].split("\n];", 1)[0]
    glyphs = bytes(int(n, 16) for n in re.findall(r"0x([0-9a-fA-F]{2})", font))
    assert len(glyphs) == 95*16
    emit("/usr/share/font.bin", glyphs)
    emit("/usr/share/compact.atlas", Path("assets/fonts/helvetica/regular.atlas").read_bytes())
    emit("/usr/share/compact-bold.atlas", Path("assets/fonts/helvetica/bold.atlas").read_bytes())
    for name in ("files-window.h", "files-model.h", "files-ops.h", "files-draw.h", "files-events.h", "compact-ui.h", "files-font.h", "audio.c", "files.c", "copy.h", "resolve.c", "esp_at.h"):
        emit("/usr/src/" + name, Path("userspace", name).read_bytes())
    emit("/usr/src/hello.c", Path("userspace/hello.c").read_bytes())
    emit("/usr/src/paint.c", Path("userspace/paint.c").read_bytes())
    emit("/usr/include/esp_at.h", Path("userspace/esp_at.h").read_bytes())
    emit("/usr/src/glmark2.c", Path("userspace/glmark2.c").read_bytes())
    emit("/usr/src/python-matrix.py", Path("userspace/python-matrix.py").read_bytes())
    for name in ("openui3d.c", "openui3d_lang.h", "openui3d_render.h"):
        emit("/usr/src/" + name, Path("userspace", name).read_bytes())
    emit("/usr/share/doc/glmark2.COPYING", Path("gpu/glmark2-COPYING").read_bytes())
    emit("/usr/share/doc/openui3d-threejs-lang.MIT", Path("assets/openui3d/THREEJS-LANG-MIT").read_bytes())
    emit("/usr/share/doom/doom1.wad", Path("build/doom/doom1.wad").read_bytes())
    emit("/usr/share/doom/doom-src.tar.gz", Path("build/doom/doom-src.tar.gz").read_bytes())
    emit("/usr/share/doom/doomgeneric-COPYING", Path("assets/doom/doomgeneric-COPYING").read_bytes())
    emit("/usr/share/doom/doom1.copyright", Path("assets/doom/doom1.copyright").read_bytes())
    emit("/usr/share/doom/README.txt", Path("assets/doom/README.txt").read_bytes())
    emit("/usr/include/kui3d.h", Path("userspace/kui3d.h").read_bytes())
    for name in ("horse", "cat", "cube", "asteroid-low"):
        emit(f"/usr/share/{name}.mesh", mesh(name))
    for name in ("desk-fan", "heat-pump", "primitives"):
        emit(f"/usr/share/openui3d/{name}.oui", Path("assets/openui3d", name + ".oui").read_bytes())
    emit("/usr/include/kui.h", Path("userspace/kui.h").read_bytes())

if Path(sys.argv[1]).stat().st_size > 12 * 1024 ** 2:
    raise SystemExit("The SDK archive exceeds the 12 MiB boot module limit")
