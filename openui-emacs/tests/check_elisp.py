#!/usr/bin/env python3
"""Static sanity checks for openui.el when GNU Emacs is unavailable.

This is not an Emacs Lisp evaluator.  It checks balanced reader delimiters
outside strings, comments, and character literals, plus a small set of
package invariants that are easy to verify textually.
"""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path


@dataclass
class Position:
    offset: int
    line: int
    column: int


PAIRS = {"(": ")", "[": "]", "{": "}"}
CLOSERS = {value: key for key, value in PAIRS.items()}


def delimiter_errors(text: str) -> list[str]:
    """Return delimiter errors after skipping Lisp strings/comments/chars."""
    stack: list[tuple[str, Position]] = []
    errors: list[str] = []
    line = 1
    line_start = 0
    index = 0
    in_string = False
    in_comment = False

    while index < len(text):
        char = text[index]

        if in_comment:
            if char == "\n":
                in_comment = False
                line += 1
                line_start = index + 1
            index += 1
            continue

        if in_string:
            if char == "\\":
                if index + 1 < len(text) and text[index + 1] == "\n":
                    line += 1
                    line_start = index + 2
                index += 2
                continue
            if char == '"':
                in_string = False
            if char == "\n":
                line += 1
                line_start = index + 1
            index += 1
            continue

        if char == ";":
            in_comment = True
            index += 1
            continue
        if char == '"':
            in_string = True
            index += 1
            continue
        if char == "?":
            # Skip character literals so delimiters such as ?( and ?\) do
            # not count as reader parentheses.  The package uses simple and
            # backslash-escaped character literals only.
            if index + 1 < len(text) and text[index + 1] == "\\":
                index += 3
            else:
                index += 2
            continue

        if char in PAIRS:
            stack.append((char, Position(index, line, index - line_start + 1)))
        elif char in CLOSERS:
            if not stack:
                errors.append(f"unmatched {char!r} at line {line}")
            else:
                opener, position = stack.pop()
                if PAIRS[opener] != char:
                    errors.append(
                        f"{opener!r} at line {position.line} closed by {char!r} at line {line}"
                    )
        if char == "\n":
            line += 1
            line_start = index + 1
        index += 1

    if in_string:
        errors.append("unterminated string at end of file")
    for opener, position in stack:
        errors.append(
            f"unclosed {opener!r} at line {position.line}, column {position.column}"
        )
    return errors


def invariant_errors(text: str) -> list[str]:
    """Check package invariants that do not require evaluating Emacs Lisp."""
    required = [
        "(define-derived-mode openui-mode prog-mode",
        "(defun openui-validate ()",
        "(defun openui-run ()",
        "(defun openui-preview ()",
        "(defun openui-indent-line ()",
        "call-process",
        "(provide 'openui)",
        ";;; openui.el ends here",
        "font-lock-defaults",
        "imenu-generic-expression",
        "outline-regexp",
    ]
    forbidden = [
        "(shell-command",
        "(call-process-shell-command",
        "start-process-shell-command",
    ]
    errors = [f"missing required fragment: {fragment}" for fragment in required if fragment not in text]
    errors.extend(
        f"forbidden shell execution fragment present: {fragment}"
        for fragment in forbidden
        if fragment in text
    )
    if not re.search(r"^;;;###autoload\n\(define-derived-mode openui-mode", text, re.M):
        errors.append("openui-mode autoload cookie is missing")
    if "(add-to-list 'auto-mode-alist" not in text or ".oui" not in text:
        errors.append(".oui auto-mode entry is missing")
    trailing = [number for number, line in enumerate(text.splitlines(), 1) if line.rstrip() != line]
    if trailing:
        errors.append(f"trailing whitespace on lines: {trailing}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("file", type=Path, help="Emacs Lisp file to check")
    args = parser.parse_args()
    text = args.file.read_text(encoding="utf-8")
    errors = delimiter_errors(text)
    if args.file.name == "openui.el":
        errors.extend(invariant_errors(text))
    if errors:
        for error in errors:
            print(f"{args.file}: error: {error}", file=sys.stderr)
        return 1
    print(f"{args.file}: static checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
