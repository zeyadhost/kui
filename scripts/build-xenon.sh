#!/usr/bin/env bash
# Build the freestanding big-endian PowerPC64 Xbox 360 (Xenon) kernel ELF32 image.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET="powerpc64-unknown-linux-gnuelfv2"
OUT_DIR="$ROOT_DIR/build/xenon"
TARGET_DIR="$OUT_DIR/target"
ENTRY_OBJ="$OUT_DIR/entry.o"
OUT_ELF="$ROOT_DIR/build/kui-xenon.elf"

for tool in clang ld.lld llvm-objcopy cargo; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: missing required build tool '$tool'" >&2
        exit 1
    }
done

mkdir -p "$OUT_DIR"

echo "==> Building bundled Xenon userspace programs..."
for program in upper say count show save copy; do
    clang --target=powerpc64-unknown-linux-gnu -mcpu=970 -mabi=elfv2 -msoft-float -mno-altivec -mno-vsx \
        -ffreestanding -fno-pic -fno-stack-protector -Os -Wall -Werror \
        -c "userspace/xenon/$program.c" -o "$OUT_DIR/$program.o"
    ld.lld -m elf64ppc -z max-page-size=4096 -T userspace/xenon/link.ld \
        "$OUT_DIR/$program.o" -o "$OUT_DIR/$program.elf"
done

echo "==> Assembling Xenon PowerPC64 entry stub..."
clang --target=powerpc64-unknown-linux-gnu -c kernel/src/arch/xenon/entry.S -o "$ENTRY_OBJ"

echo "==> Building kui bare-metal PowerPC64 BE Xenon kernel..."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
export RUSTC_BOOTSTRAP=1
export CARGO_TARGET_POWERPC64_UNKNOWN_LINUX_GNUELFV2_RUSTFLAGS="-C target-cpu=970 -C relocation-model=static -C linker=ld.lld -C linker-flavor=ld.lld -C link-arg=-Tlinker-xenon.ld -C link-arg=$ENTRY_OBJ"

(
    cd kernel
    cargo build --release --locked \
        -Zbuild-std=core,alloc,compiler_builtins \
        -Zbuild-std-features=compiler-builtins-mem \
        --target "$TARGET" \
        --target-dir "$TARGET_DIR"
)

RAW_ELF="$TARGET_DIR/$TARGET/release/kui-kernel"
echo "==> Converting ELF64 payload to big-endian ELF32 container for XeLL..."
llvm-objcopy -O elf32-powerpc "$RAW_ELF" "$OUT_ELF"

python3 - "$OUT_ELF" <<'VERIFY'
import struct, sys
from pathlib import Path

path = Path(sys.argv[1])
data = path.read_bytes()
if len(data) < 52 or data[:6] != b"\x7fELF\x01\x02":
    raise SystemExit(f"{path}: expected big-endian ELF32 header")
etype, emachine, _, entry = struct.unpack_from(">HHII", data, 16)
if (etype, emachine, entry) != (2, 20, 0x01200000):
    raise SystemExit(
        f"{path}: unexpected ELF fields type={etype} machine={emachine} entry={entry:#x}"
    )
print(f"==> Built {path.name} ({len(data):,} bytes, ELF32 BE PPC, entry={entry:#x})")
VERIFY
