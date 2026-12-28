"""Verify the actual ISO, including redistributable sources and both icon banks."""
import csv
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile


def verify(root):
    source = Path("assets/icons/se98")
    shipped = root / "icon-source" / source
    for name in ("LICENSE", "origins.tsv", "README.md"):
        assert (source / name).read_bytes() == (shipped / name).read_bytes(), name
    for name in ("COPYING", "source.json"):
        path = Path("assets/fonts/helvetica") / name
        assert path.read_bytes() == (root / "font-source" / path).read_bytes(), path
    for name in ("OFL.txt", "regular.atlas", "bold.atlas"):
        path = Path("assets/fonts/terminus") / name
        assert path.read_bytes() == (root / "font-source" / path).read_bytes(), path
    assert (root / "icon-source/LICENSE").read_bytes() == Path("LICENSE").read_bytes()
    boot = root / "boot"
    config = (boot / "limine/limine.conf").read_text()
    entries = config.split("protocol: limine")[1:]
    assert entries
    for entry in entries:
        for module in ("kui-icons.rgba", "se98.rgba"):
            assert entry.count("module_path: boot():/boot/" + module) == 1, module
    assert (boot / "kui-icons.rgba").read_bytes() == Path("assets/icons/kui-icons.rgba").read_bytes()
    kernel = (boot / "kui-kernel").read_bytes()
    pack = (boot / "se98.rgba").read_bytes()
    assert pack[:8] == b"KUIICON1" and len(pack) == 8 + 65 * 5120
    with (shipped / "origins.tsv").open() as manifest:
        rows = list(csv.DictReader(manifest, delimiter="\t"))
    assert len(rows) == 130
    assert set(shipped.rglob("*.png")) == {shipped / row["file"] for row in rows}
    cursor = 8
    for row in rows[::2] + rows[1::2]:
        file = shipped / row["file"]
        assert not file.is_symlink() and file.is_file()
        assert hashlib.sha256(file.read_bytes()).hexdigest() == row["sha256"], file
        pixels = subprocess.check_output([shutil.which("magick") or "convert", file,
                                          "-depth", "8", "rgba:-"])
        assert len(pixels) == int(row["size"]) ** 2 * 4
        assert pack[cursor:cursor+len(pixels)] == pixels, file
        assert pixels not in kernel, file
        cursor += len(pixels)
    assert cursor == len(pack)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        args = ["xorriso", "-osirrox", "on", "-indev", "build/kui.iso"]
        root = Path(tmp)
        for path in ("boot/limine/limine.conf", "boot/kui-kernel", "boot/se98.rgba",
                     "boot/kui-icons.rgba", "icon-source", "font-source"):
            target = root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            args.extend(["-extract", "/" + path, target])
        subprocess.run(args, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        verify(root)
    print("ISO modules, 130 native sprites, provenance, notices and kernel separation passed")
