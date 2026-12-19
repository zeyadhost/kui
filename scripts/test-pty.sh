#!/bin/bash
# Host-run unit tests for the kernel PTY pair. The kernel crate targets
# bare metal and cannot run a test harness, so compile the self-contained
# module directly against a minimal host build of its spin dependency.
set -e
cd "$(dirname "$0")/.."
mkdir -p build
spin_src=$(ls "$HOME"/.cargo/registry/src/*/spin-0.9*/src/lib.rs 2>/dev/null | head -1)
if [ -z "$spin_src" ]; then
  echo "spin source missing; run cargo test to populate the registry" >&2
  exit 1
fi
rustc --edition 2021 --crate-type rlib --crate-name spin --cap-lints allow \
  --cfg 'feature="mutex"' --cfg 'feature="spin_mutex"' -O "$spin_src" -o build/libspin-host.rlib
rustc --edition 2021 --test kernel/src/pty.rs --extern spin=build/libspin-host.rlib -o build/test-pty
./build/test-pty
