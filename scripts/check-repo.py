#!/usr/bin/env python3
"""Check tracked artifact paths and the root router's local links."""

import argparse
import re
import subprocess
import unittest
from pathlib import Path, PurePosixPath
from urllib.parse import unquote, urlsplit


PLAN_DIRS = {"plan", "plans", "files"}
PLAN_FILES = {"plan.md", "plans.md"}
PR_NOTE = re.compile(r"^pr[-_]?\d+(?:[-_].*)?\.(?:md|mdx|txt|png|jpe?g|webp)$")
MARKDOWN_LINK = re.compile(r"\[[^\]\n]*\]\(([^)\s]+)\)")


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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        unittest.main(argv=[__file__])
        return
    root = Path(__file__).resolve().parent.parent
    paths = set(subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
                .decode().rstrip("\0").split("\0"))
    problems = [f"{path}: track the work in an issue instead" for path in artifact_paths(paths)]
    if "AGENTS.md" in paths:
        router = (root / "AGENTS.md").read_text()
        problems.extend(f"AGENTS.md: untracked or missing link {path}"
                        for path in broken_router_links(router, paths))
    if problems:
        raise SystemExit("\n".join(problems))


if __name__ == "__main__":
    main()
