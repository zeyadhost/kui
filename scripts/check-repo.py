#!/usr/bin/env python3
"""Check tracked artifact paths and the root router's local links."""

import argparse
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path, PurePosixPath
from urllib.parse import unquote, urlsplit


PLAN_DIRS = {"plan", "plans", "files"}
PLAN_FILES = {"plan.md", "plans.md"}
PR_NOTE = re.compile(r"^pr[-_]?\d+(?:[-_].*)?\.(?:md|mdx|txt|png|jpe?g|webp)$")
MARKDOWN_LINK = re.compile(r"\[[^\]\n]*\]\(([^)\s]+)\)")
ROUTER_LIMIT_BYTES = 1024
BUILD_DIRS = {"build", "target", "limine", "__pycache__"}


def artifact_paths(paths):
    for name in sorted(paths):
        *directories, filename = PurePosixPath(name.casefold()).parts
        if any(part.lstrip(".") in PLAN_DIRS for part in directories):
            yield name
        elif filename in PLAN_FILES or PR_NOTE.fullmatch(filename):
            yield name


def broken_router_links(source, paths):
    for link in MARKDOWN_LINK.findall(source):
        target = urlsplit(link)
        if not target.scheme and not target.netloc and target.path:
            path = PurePosixPath(unquote(target.path)).as_posix()
            if path not in paths:
                yield link


def repository_paths(root):
    if (root / ".git").exists():
        listed = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
        return {os.fsdecode(path) for path in listed.split(b"\0") if path}
    paths = set()
    for directory, subdirectories, files in os.walk(root):
        subdirectories[:] = [name for name in subdirectories if name not in BUILD_DIRS]
        relative = Path(directory).relative_to(root)
        paths.update((relative / name).as_posix() for name in files)
    return paths


class PolicyTests(unittest.TestCase):
    def test_only_artifact_paths_are_blocked(self):
        blocked = {
            "plans/active.md", ".claude/Plans/run.md", "docs/files/figure.png",
            "PLAN.md", "docs/pr-81-setup.md", "assets/PR_81.png",
        }
        allowed = {"docs/adr/0001-save.md", "openui-core/src/files.rs", "assets/logo.png"}
        self.assertEqual(set(artifact_paths(blocked | allowed)), blocked)

    def test_router_only_requires_local_targets(self):
        text = "[UI](./DESIGN.md#tabs) [External](https://example.org) [Gone](docs/old.md)"
        self.assertEqual(list(broken_router_links(text, {"DESIGN.md"})), ["docs/old.md"])

    def test_exported_tree_checks_source_and_ignores_build_products(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name in ("docs/plans/active.md", "Makefile", "build/files/test.png",
                         "kernel/target/files/report.txt"):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            paths = repository_paths(root)
            self.assertEqual(paths, {"docs/plans/active.md", "Makefile"})
            self.assertEqual(list(artifact_paths(paths)), ["docs/plans/active.md"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        unittest.main(argv=[__file__])
        return
    root = Path(__file__).resolve().parent.parent
    paths = repository_paths(root)
    problems = [f"{path}: track the work in an issue instead" for path in artifact_paths(paths)]
    if "AGENTS.md" in paths:
        router = (root / "AGENTS.md").read_bytes()
        if len(router) > ROUTER_LIMIT_BYTES:
            problems.append(f"AGENTS.md: keep the router within {ROUTER_LIMIT_BYTES} bytes")
        problems.extend(f"AGENTS.md: untracked or missing link {path}"
                        for path in broken_router_links(router.decode(), paths))
    if problems:
        raise SystemExit("\n".join(problems))


if __name__ == "__main__":
    main()
