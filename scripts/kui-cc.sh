#!/usr/bin/env bash
# Host-side compiler for the same static x86-64 ABI that the guest runs.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
bash "$root/scripts/build-tools.sh"
exec "$root/build/tools/sdk/bin/musl-gcc" -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie \
     -I"$root/userspace" -Wl,-z,separate-code "$@"
