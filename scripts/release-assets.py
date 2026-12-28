#!/usr/bin/env python3
"""Package kui boot media and native QMP screenshots. Never publish."""
import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import subprocess
import tempfile
import zipfile
from contextlib import contextmanager
from pathlib import Path

REPOSITORY = "github.com/zeyadhost/kui"
# limine-bootloader/limine v9.x-binary. Pin both the EFI image and installer.
LIMINE_COMMIT = "ee5d29cd0a8034612dcd1df3f00052480db785c5"
SCENES = ("desktop.png", "start.png", "terminal.png")
XBOX_FILES = ("xenon.elf", "kboot.conf", "se98.bin", "artwork.zip",
              "kui-xenon.iso", "kui-xenon-usb.img", "README-XBOX360.txt")


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def capture(iso, folder):
    boot = runpy.run_path("scripts/check-viewers.py")["boot"]
    # Linux limits the entire QMP socket path to 107 bytes. Neither the
    # checkout nor TMPDIR is bounded. Keep the bundle on its own filesystem.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="kui-qmp-") as tmp:
        runtime = Path(tmp)
        (runtime / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        with boot(runtime, "release", captures=folder, boot_iso=iso) as (keys, snap):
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


def includes_xbox(tag):
    return tuple(map(int, tag.removeprefix("v").split("."))) >= (0, 5, 0)


def names(tag):
    suffixes = ["x86_64.iso", "desktop.png", "captures.zip"]
    if includes_xbox(tag):
        suffixes.append("xbox360.zip")
    return sorted(f"kui-{tag}-{suffix}" for suffix in suffixes)


def package_xbox(source, target, commit):
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as archive:
        for name in XBOX_FILES:
            archive.write(source / name, name)
        archive.writestr("COMMIT.txt", commit + "\n")


def verify_xbox(path, commit):
    with zipfile.ZipFile(path) as archive:
        if (sorted(archive.namelist()) != sorted((*XBOX_FILES, "COMMIT.txt"))
                or any(not entry.file_size for entry in archive.infolist())
                or archive.read("COMMIT.txt") != (commit + "\n").encode()
                or archive.testzip()):
            raise SystemExit("Incomplete, damaged or mismatched Xbox 360 archive")


def capture_notes(image, commit):
    return (f"Native QEMU screenshots of {image.name} (Compact).\n"
            f"kui commit {commit}\nLimine commit {LIMINE_COMMIT}\n"
            f"ISO SHA-256 {digest(image)}\nDesktop, Start menu and Terminal.\n")


@contextmanager
def verified_bundle(bundle, tag):
    with tempfile.TemporaryDirectory() as tmp:
        # A rebuild may move the old bundle aside and reuse its path. Read
        # the build record and all digests from the same private copy.
        original = bundle.stat()
        staged = Path(tmp) / "staged"
        shutil.copytree(bundle, staged)
        if not os.path.samestat(original, bundle.stat()):
            raise SystemExit("Staged bundle replaced while copying")
        commit = _verify_contents(staged, tag)
        yield staged, commit
        if not os.path.samestat(original, bundle.stat()):
            raise SystemExit("Staged bundle replaced during verification")


def verify(folder, tag):
    with verified_bundle(folder, tag) as (_, commit):
        return commit


def _verify_contents(folder, tag):
    expected = names(tag)
    manifest = folder / "SHA256SUMS"
    for name in [*expected, manifest.name]:
        path = folder / name
        if not path.is_file() or not path.stat().st_size:
            raise SystemExit(f"Missing or empty release asset: {path}")
    if set(folder.iterdir()) != {folder / name for name in (*expected, manifest.name)}:
        raise SystemExit(f"Unexpected files in {folder}")
    if manifest.read_bytes() != "".join(f"{digest(folder/name)}  {name}\n" for name in expected).encode():
        raise SystemExit("SHA256SUMS must cover all release assets with matching digests")
    with zipfile.ZipFile(folder / f"kui-{tag}-captures.zip") as archive:
        if set(archive.namelist()) != {*SCENES, "README.txt"} or archive.testzip():
            raise SystemExit("Incomplete or damaged captures archive")
        if archive.read("desktop.png") != (folder / f"kui-{tag}-desktop.png").read_bytes():
            raise SystemExit("Desktop screenshot differs from the archived frame")
        notes = archive.read("README.txt").decode("utf-8")
        commit = re.search(r"^kui commit ([0-9a-f]{40})$", notes, re.MULTILINE)
        if not commit or notes != capture_notes(folder / f"kui-{tag}-x86_64.iso", commit[1]):
            raise SystemExit("Missing or inconsistent build record in captures ZIP")
    if includes_xbox(tag):
        verify_xbox(folder / f"kui-{tag}-xbox360.zip", commit[1])
    # A publisher must have every file. Only downloaders use --ignore-missing.
    subprocess.run(["sha256sum", "-c", "SHA256SUMS"], cwd=folder, check=True)
    return commit[1]


def snapshot(tag, draft, expected, commit):
    host, repo = REPOSITORY.split("/", 1)
    # Resolve the exact ref to a commit, including annotated tags.
    remote_commit = subprocess.check_output([
        "gh", "api", "--hostname", host, f"repos/{repo}/commits/refs/tags/{tag}",
        "--jq", ".sha",
    ], text=True).strip()
    if remote_commit != commit:
        raise SystemExit(f"GitHub tag {tag} resolves to {remote_commit}, expected {commit}")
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
    # Older gh versions omit digest. In every case check all downloaded
    # bytes independently, and compare the asset IDs across the download.
    if set(expected) != {a["name"] for a in assets}:
        raise SystemExit("GitHub asset names differ from the staged bundle")
    for asset in assets:
        size, checksum = expected[asset["name"]]
        if asset.get("size", size) != size or asset.get("digest") not in (None, checksum):
            raise SystemExit(f"GitHub asset size or digest differs: {asset['name']}")
    return data["databaseId"], sorted(a["id"] for a in assets)


def check_stream(tag, name, size, checksum):
    # No remote bytes go to disk. Read at most the staged size plus one
    # byte, even if the asset changed after the first metadata check.
    command = ["gh", "release", "download", tag, "--repo", REPOSITORY,
               "--pattern", name, "--output", "-"]
    remaining = size
    actual = hashlib.sha256()
    with subprocess.Popen(command, stdout=subprocess.PIPE, bufsize=0) as proc:
        try:
            while True:
                chunk = proc.stdout.read(min(64 * 1024, remaining + 1))
                if not chunk:
                    break
                remaining -= len(chunk)
                if remaining < 0:
                    raise SystemExit(f"Downloaded asset exceeds staged size: {name}")
                actual.update(chunk)
            if proc.wait():
                raise SystemExit(f"GitHub download failed: {name}")
        except BaseException:
            # Stop the writer before the context manager waits for it.
            proc.kill()
            raise
    if remaining or "sha256:" + actual.hexdigest() != checksum:
        raise SystemExit(f"Downloaded asset differs from the staged release: {name}")


def check_upload(tag, bundle, draft):
    with verified_bundle(bundle, tag) as (staged, commit):
        expected = {p.name: (p.stat().st_size, "sha256:" + digest(p)) for p in staged.iterdir()}
        before = snapshot(tag, draft, expected, commit)
        # Only the staged archive is parsed. Its digest covers the build
        # record too, so a matching remote ZIP must contain the same record.
        for name, (size, checksum) in expected.items():
            check_stream(tag, name, size, checksum)
        if snapshot(tag, draft, expected, commit) != before:
            raise SystemExit("Release or assets replaced during verification")
    print(f"Verified {REPOSITORY} {tag} release {before[0]} at time of download")


def release_env():
    return {k: v for k, v in os.environ.items()
            if not k.startswith("KUI_") and k != "CARGO_TARGET_DIR"}


def pinned_limine(root):
    dest = root / "limine"
    subprocess.run(["git", "init", "-q", dest], check=True)
    subprocess.run(["git", "fetch", "--depth=1",
                    "https://github.com/limine-bootloader/limine.git", LIMINE_COMMIT],
                   cwd=dest, check=True)
    subprocess.run(["git", "checkout", "--detach", LIMINE_COMMIT], cwd=dest, check=True)
    if not (dest / "BOOTX64.EFI").is_file():
        raise SystemExit("Pinned Limine checkout lacks BOOTX64.EFI")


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
        pinned_limine(root)
        subprocess.run(["./scripts/build-iso.sh"], cwd=root, env=release_env(), check=True)
        if includes_xbox(tag):
            subprocess.run(["make", "xenon-package"], cwd=root, env=release_env(), check=True)
        package(root / "build/kui.iso", tag, target, commit)


def package(iso, tag, dest, commit):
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
            archive.writestr("README.txt", capture_notes(image, commit))
            for name in SCENES:
                archive.write(work / name, name)
        if includes_xbox(tag):
            package_xbox(iso.parent / "xenon-dist", bundle / f"kui-{tag}-xbox360.zip", commit)
        (bundle / "SHA256SUMS").write_text(
            "".join(f"{digest(bundle/name)}  {name}\n" for name in names(tag))
        )
        _verify_contents(bundle, tag)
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
