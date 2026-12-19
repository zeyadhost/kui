"""Assemble a read-only /bin USTAR volume from the actual guest build."""
from pathlib import Path
import os
import re
import sys
import tarfile

boot = Path(sys.argv[1])
programs = {name: boot / (name + ".elf") for name in ("busybox", "audio", "files", "pkg", "paint", "glmark2", "tcc", "fetch", "monid", "gateway", "resolve", "print", "xserver")}
for name in ("cat", "echo", "edit", "sleep", "supervise", "netcheck"):
    programs[name] = boot / f"linux-{name}.elf"
programs["demo"] = boot / "linux-demo.elf"
if (boot / "xdemo.elf").exists():
    programs["xdemo"] = boot / "xdemo.elf"
programs["xserver"] = boot / "x11-server.elf"
programs["dyncheck"] = boot / "dynamic-probe.elf"
programs["words"] = boot / "linux-text.elf"
aliases = {name: "words" for name in ("lines", "uppercase", "reverse")}
aliases["horse"] = "glmark2"
tables = Path("build/tools/busybox-1.36.1/include/applet_tables.h").read_text()
for name in re.findall(r'^"([a-z0-9_-]+)" "\\0"$', tables, re.M):
    if name not in programs:
        aliases[name] = "busybox"
if not {"sh", "ash", "grep"} <= aliases.keys():
    raise SystemExit("Missing BusyBox applets")
if os.getenv("KUI_BIN_DIR"):
    for path in sorted(Path(os.environ["KUI_BIN_DIR"]).iterdir()):
        if (path.is_symlink() or not path.is_file() or not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,63}", path.name)
                or path.name in programs or path.name in aliases):
            raise SystemExit(f"Invalid or conflicting program: {path.name}")
        programs[path.name] = path
if len(programs) + len(aliases) > 256:
    raise SystemExit("Too many /bin entries")
with tarfile.open(boot / "bin.tar", "w", format=tarfile.USTAR_FORMAT) as archive:
    for name, path in programs.items():
        info = tarfile.TarInfo(name)
        info.mode = 0o555
        info.size = path.stat().st_size
        with path.open("rb") as f:
            if info.size > 1024 * 1024 or f.read(6) != b"\x7fELF\x02\x01":
                raise SystemExit(f"Expected a little-endian ELF64 program up to 1 MiB: {path}")
            f.seek(0)
            archive.addfile(info, f)
    for name, target in aliases.items():
        info = tarfile.TarInfo(name)
        info.mode = 0o555
        info.type = tarfile.LNKTYPE
        info.linkname = target
        archive.addfile(info)
if (boot / "bin.tar").stat().st_size > 8 * 1024 ** 2:
    raise SystemExit("The /bin archive exceeds the 8 MiB boot module limit")
