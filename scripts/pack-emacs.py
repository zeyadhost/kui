#!/usr/bin/env python3
"""Pack the pinned Emacs build as immutable /usr boot assets."""
import sys
from pathlib import Path

if len(sys.argv) != 5:
    raise SystemExit("usage: pack-emacs.py EMACS PDUMP SOURCE OUT")
emacs, pdump, source, out = map(Path, sys.argv[1:])
root = emacs.parent.parent.parent
entries = [
    (b"/usr/local/bin/emacs", emacs.read_bytes()),
    (b"/usr/local/bin/emacs.pdmp", pdump.read_bytes()),
]

def add_file(root: Path, file: Path, prefix: str):
    rel = file.relative_to(root).as_posix()
    entries.append((f"{prefix}{rel}".encode(), file.read_bytes()))

lisp = source / "lisp"
for file in sorted(lisp.rglob("*.elc")):
    add_file(lisp, file, "/usr/local/share/emacs/30.1/lisp/")
# A small number of generated Lisp data files are intentionally never
# byte-compiled upstream (subdirs.el, loadup.el, character properties).
for file in sorted(lisp.rglob("*.el")):
    if not file.with_suffix(".elc").exists():
        add_file(lisp, file, "/usr/local/share/emacs/30.1/lisp/")

etc = source / "etc"
for file in sorted(p for p in etc.rglob("*") if p.is_file()):
    add_file(etc, file, "/usr/local/share/emacs/30.1/etc/")

# DOC is generated in the build tree and installed below etc/.
build_doc = emacs.parent.parent / "etc/DOC"
if build_doc.exists():
    entries.append((b"/usr/local/share/emacs/30.1/etc/DOC", build_doc.read_bytes()))

# libX11 is statically linked but still reads its locale/compose database at
# runtime. The pinned build configures that data directory as /usr/local/share.
x11_locale = root / "build/x11/sysroot/usr/local/share/X11/locale"
if x11_locale.exists():
    for file in sorted(p for p in x11_locale.rglob("*") if p.is_file()):
        add_file(x11_locale, file, "/usr/local/share/X11/locale/")

# Emacs probes its architecture-dependent libexec directory even when the
# portable dump was found beside the executable. Create the directory so a
# normal terminal launch does not start with a spurious warning.
entries.append((b"/usr/local/libexec/emacs/30.1/x86_64-pc-linux-musl/.keep", b""))

with out.open("wb") as f:
    for path, data in entries:
        f.write(len(path).to_bytes(2, "little"))
        f.write(len(data).to_bytes(4, "little"))
        f.write(path)
        f.write(data)
print(f"packed {len(entries)} Emacs files ({sum(len(d) for _, d in entries)} bytes)")
