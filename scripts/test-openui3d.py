#!/usr/bin/env python3
"""Host-side deterministic checks for the native OpenUI 3D parser and rasterizer."""
from pathlib import Path
import hashlib
import os
import struct
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
build = root / "build"
build.mkdir(exist_ok=True)
binpath = build / "openui3d-host"
compile_cmd = [
    "cc", "-std=gnu11", "-O2", "-Wall", "-Wextra", "-Werror",
    str(root / "userspace/openui3d.c"), "-lm", "-o", str(binpath),
]
subprocess.run(compile_cmd, check=True, cwd=root)
unitpath = build / "openui3d-unit-asan"
subprocess.run([
    "cc", "-std=gnu11", "-O1", "-g", "-Wall", "-Wextra", "-Werror",
    "-fsanitize=address,undefined", str(root / "scripts/test-openui3d-unit.c"),
    "-lm", "-o", str(unitpath),
], check=True, cwd=root)
unitenv = dict(os.environ)
unitenv["ASAN_OPTIONS"] = "detect_leaks=0"
subprocess.run([str(unitpath)], check=True, cwd=root, env=unitenv)


def run(*args, expect=0):
    result = subprocess.run([str(binpath), *map(str, args)], cwd=root,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode != expect:
        raise AssertionError((args, result.returncode, result.stdout, result.stderr))
    return result.stdout.decode()


def ppm(path):
    data = Path(path).read_bytes()
    assert data.startswith(b"P6\n480 270\n255\n")
    pixels = data.split(b"\n", 3)[3]
    assert len(pixels) == 480*270*3
    return pixels

with tempfile.TemporaryDirectory() as tmpname:
    tmp = Path(tmpname)
    hashes = []
    for scene in ("desk-fan", "heat-pump", "primitives"):
        src = root / "assets/openui3d" / (scene + ".oui")
        ref = tmp / (scene + ".ppm")
        out = run("--check", src, ref)
        assert "triangles" in out and "objects" in out
        image = ppm(ref)
        assert len(set(image[i:i+3] for i in range(0, len(image), 3))) > 48
        hashes.append(hashlib.sha256(image).hexdigest())
        # A second run is byte deterministic on the same host binary.
        ref2 = tmp / (scene + "-again.ppm")
        run("--check", src, ref2)
        assert hashlib.sha256(ppm(ref2)).hexdigest() == hashes[-1]

    pattern = tmp / "fan-%d.ppm"
    run("--check", root / "assets/openui3d/desk-fan.oui", pattern, "--frames", "4")
    frames = [ppm(pattern.as_posix() % i) for i in range(4)]
    assert frames[0] != frames[2], "spin and flow animation did not change the reference frame"

    bad = tmp / "bad.oui"
    bad.write_text("root = Figure(\"broken\", [Box([1,1,1],)\n")
    result = subprocess.run([str(binpath), "--check", str(bad)], cwd=root,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert result.returncode != 0
    assert b"expected" in result.stderr or b"unexpected" in result.stderr

print("OpenUI 3D parser, renderer, determinism, animation and failure-path checks passed")
