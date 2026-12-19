#!/bin/sh
# Run the openui-emacs checks available on this machine.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

python3 "$ROOT/tests/check_elisp.py" "$ROOT/openui.el"
python3 "$ROOT/tests/check_elisp.py" "$ROOT/tests/openui-tests.el"

EMACS=${EMACS:-emacs}

if command -v "$EMACS" >/dev/null 2>&1; then
    "$EMACS" -Q --batch -L "$ROOT" \
        -l "$ROOT/tests/openui-tests.el" \
        -f ert-run-tests-batch-and-exit
else
    echo "GNU Emacs not found; ERT tests were not executed (static checks passed)" >&2
fi
