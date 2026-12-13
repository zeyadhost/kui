#!/usr/bin/env python3
"""Package a standard kui ISO and native QMP screenshots. Never publish."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import zipfile


REPOSITORY = "github.com/zeyadhost/kui"
SCENES = ("desktop.png", "start.png", "terminal.png")


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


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


def snapshot(tag, draft, expected):
    data = json.loads(subprocess.check_output([
        "gh", "release", "view", tag, "--repo", REPOSITORY,
        "--json", "databaseId,tagName,isDraft,assets",
    ]))
    if data["tagName"] != tag or data["isDraft"] != draft:
        state = "draft" if draft else "published release"
        raise SystemExit(f"Expected {REPOSITORY} {state} for {tag}")
    assets = data["assets"]
    if len(assets) != len(expected) or any(a["state"] != "uploaded" for a in assets):
        raise SystemExit("Incomplete GitHub asset list")
    if {a["name"]: a["digest"] for a in assets} != expected:
        raise SystemExit("GitHub asset names or digests differ from the staged bundle")
    return data["databaseId"], sorted(a["id"] for a in assets)


def check_upload(tag, bundle, draft):
    verify(bundle, tag)
    expected = {p.name: "sha256:" + digest(p) for p in bundle.iterdir()}
    before = snapshot(tag, draft, expected)
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["gh", "release", "download", tag, "--repo", REPOSITORY,
                        "--dir", tmp], check=True)
        remote = Path(tmp)
        verify(remote, tag)
        if {p.name: "sha256:" + digest(p) for p in remote.iterdir()} != expected:
            raise SystemExit("Downloaded files differ from the staged release")
    if snapshot(tag, draft, expected) != before:
        raise SystemExit("Release or assets replaced during verification")
    print(f"Verified {REPOSITORY} {tag} release {before[0]} at time of download")


def build_release(commit, tag, target):
    # A concurrent make iso can replace both build/kui.iso and its source
    # tree. Build the checked commit in a private directory outside Cargo's workspace.
    with tempfile.TemporaryDirectory(prefix="kui-release-") as tmp:
        root = Path(tmp)
        archive = root / "source.tar"
        subprocess.run(["git", "archive", "--output", archive, commit], check=True)
        subprocess.run(["tar", "-xf", archive, "-C", root], check=True)
        # Only reuse downloads whose hashes the build scripts verify again.
        for pattern in ("tools/*.tar.gz", "tools/*.tar.bz2", "tools/cacert-*.pem", "gpu/glmark.tar.gz"):
            for src in Path("build").glob(pattern):
                (root / src.parent).mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, root / src)
        env = dict(os.environ, KUI_WIFI_PROBE="0", KUI_SELFTEST="0", KUI_GPU_PROFILE="0", KUI_LINUX_ELF="")
        env.pop("CARGO_TARGET_DIR", None)
        subprocess.run(["./scripts/build-iso.sh"], cwd=root, env=env, check=True)
        package(root / "build/kui.iso", tag, target)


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
    action.add_argument("--check-upload", action="store_true", help="verify the upstream draft")
    action.add_argument("--published", action="store_true", help="verify the upstream published release")
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.tag):
        parser.error("expected a tag such as v0.2.1")
    target = Path("build/release") / args.tag
    if args.verify:
        verify(target, args.tag)
    elif args.check_upload or args.published:
        check_upload(args.tag, target, draft=args.check_upload)
    else:
        head = subprocess.check_output(["git", "rev-parse", "HEAD"])
        tagged = subprocess.check_output(["git", "rev-parse", "--verify", f"refs/tags/{args.tag}^{{commit}}"])
        if tagged != head or subprocess.check_output(["git", "status", "--porcelain"]):
            parser.error("build from a clean checkout of the release tag")
        if target.exists():
            parser.error(f"move the previous bundle out of {target} first")
        build_release(tagged.decode().strip(), args.tag, target)
