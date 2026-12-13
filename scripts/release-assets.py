#!/usr/bin/env python3
"""Package a standard kui ISO and native QMP screenshots. Never publish."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import zipfile


SCENES = ("desktop.png", "start.png", "terminal.png")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def capture(iso, folder):
    boot = runpy.run_path("scripts/check-viewers.py")["boot"]
    (folder / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    with boot(folder, "release", captures=folder, boot_iso=iso) as (keys, snap):
        snap("desktop")
        keys("meta_l")
        snap("start")
        keys("esc", "f3")
        snap("terminal")
    frames = [(folder / name).read_bytes() for name in SCENES]
    if len(set(frames)) != len(frames) or any(
        not frame.startswith(b"\x89PNG\r\n\x1a\n") for frame in frames
    ):
        raise SystemExit("Missing, invalid or duplicate QEMU screenshots")


def names(tag):
    return sorted(f"kui-{tag}-{suffix}" for suffix in ("x86_64.iso", "desktop.png", "captures.zip"))


def verify(folder, tag):
    expected = names(tag)
    manifest = folder / "SHA256SUMS"
    for name in [*expected, manifest.name]:
        path = folder / name
        if not path.is_file() or not path.stat().st_size:
            raise SystemExit(f"Missing or empty release asset: {path}")
    if set(folder.iterdir()) != {folder / name for name in (*expected, manifest.name)}:
        raise SystemExit(f"Unexpected files in {folder}")
    if manifest.read_bytes() != "".join(f"{digest(folder/name)}  {name}\n" for name in expected).encode():
        raise SystemExit("SHA256SUMS must cover all three release assets with matching digests")
    with zipfile.ZipFile(folder / f"kui-{tag}-captures.zip") as archive:
        if set(archive.namelist()) != {*SCENES, "README.txt"} or archive.testzip():
            raise SystemExit("Incomplete or damaged captures archive")
        if archive.read("desktop.png") != (folder / f"kui-{tag}-desktop.png").read_bytes():
            raise SystemExit("Desktop screenshot differs from the archived frame")
    # A publisher must have every file. Only downloaders use --ignore-missing.
    subprocess.run(["sha256sum", "-c", "SHA256SUMS"], cwd=folder, check=True)


def check_upload(tag, bundle):
    verify(bundle, tag)
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["gh", "release", "download", tag, "--dir", tmp], check=True)
        remote = Path(tmp)
        verify(remote, tag)
        if (remote / "SHA256SUMS").read_bytes() != (bundle / "SHA256SUMS").read_bytes():
            raise SystemExit("Uploaded files differ from the staged release")


def package(iso, tag, dest):
    if not iso.is_file() or not iso.stat().st_size:
        raise SystemExit(f"Missing or empty release ISO: {iso}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        raise SystemExit(f"Refusing to reuse {dest}. Move the previous bundle first.")
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        work = Path(tmp).resolve()
        bundle = work / "bundle"
        bundle.mkdir()
        image = bundle / f"kui-{tag}-x86_64.iso"
        shutil.copyfile(iso, image)
        capture(image, work)
        shutil.copyfile(work / "desktop.png", bundle / f"kui-{tag}-desktop.png")
        with zipfile.ZipFile(bundle / f"kui-{tag}-captures.zip", "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("README.txt", f"Native QEMU screenshots of {image.name} (Compact).\n"
                             f"ISO SHA-256 {digest(image)}\nDesktop, Start menu and Terminal.\n")
            for name in SCENES:
                archive.write(work / name, name)
        (bundle / "SHA256SUMS").write_text(
            "".join(f"{digest(bundle/name)}  {name}\n" for name in names(tag))
        )
        verify(bundle, tag)
        bundle.rename(dest)
    print(f"Verified release assets in {dest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="vMAJOR.MINOR.PATCH")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--verify", action="store_true", help="verify an existing bundle only")
    action.add_argument("--check-upload", action="store_true", help="compare GitHub assets with the local bundle")
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.tag):
        parser.error("expected a tag such as v0.2.1")
    target = Path("build/release") / args.tag
    if args.verify:
        verify(target, args.tag)
    elif args.check_upload:
        check_upload(args.tag, target)
    else:
        head = subprocess.check_output(["git", "rev-parse", "HEAD"])
        tagged = subprocess.check_output(["git", "rev-parse", "--verify", f"refs/tags/{args.tag}^{{commit}}"])
        if tagged != head or subprocess.check_output(["git", "status", "--porcelain"]):
            parser.error("build from a clean checkout of the release tag")
        if target.exists():
            parser.error(f"move the previous bundle out of {target} first")
        env = dict(os.environ, KUI_WIFI_PROBE="0", KUI_SELFTEST="0", KUI_GPU_PROFILE="0", KUI_LINUX_ELF="")
        subprocess.run(["./scripts/build-iso.sh"], env=env, check=True)
        package(Path("build/kui.iso"), args.tag, target)
