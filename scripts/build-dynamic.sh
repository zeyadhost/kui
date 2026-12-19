#!/usr/bin/env bash
# Build a self-contained userspace interpreter and a genuine PIE + DSO pair.
set -euo pipefail
boot="$1/boot"
# shellcheck disable=SC2054 # commas are inside compiler/ld option values
common=(-Os -march=x86-64 -mno-avx -mgeneral-regs-only -fno-builtin -fno-stack-protector
        -fno-asynchronous-unwind-tables -nostdlib -Wl,-z,separate-code)
cc "${common[@]}" -static -no-pie -fno-pie -Wl,-Ttext-segment=0x60000000 \
   -o "$boot/ld-kui.so" userspace/ld-kui.c
cc "${common[@]}" -fPIC -shared -Wl,--version-script=scripts/dynamic.map -Wl,-soname,libkui-demo.so -Wl,--hash-style=sysv \
   -o "$boot/libkui-demo.so" scripts/dynamic-library.c
cc "${common[@]}" -fPIE -pie -Wl,--dynamic-linker=/lib/ld-kui.so \
   -o "$boot/dynamic-probe.elf" scripts/dynamic-probe.c -L"$boot" -lkui-demo
if [[ ${KUI_SELFTEST:-0} == 1 ]]; then
    cc "${common[@]}" -fPIC -shared -Wl,--version-script=scripts/dynamic.map -Wl,-soname,libtest.so.1 -Wl,--hash-style=sysv \
       -o "$boot/test-library.bin" scripts/dynamic-library.c
    cc "${common[@]}" -fPIE -pie -Wl,--dynamic-linker=/lib/ld-kui.so \
       -o "$boot/test-client.bin" scripts/dynamic-probe.c "$boot/test-library.bin"
    for asset in test-library.bin test-client.bin; do
        sed -i "/module_path: .*linux-text.elf/a\\    module_path: boot():/boot/$asset" "$boot/limine/limine.conf"
    done
fi
for asset in ld-kui.so libkui-demo.so dynamic-probe.elf; do
    sed -i "/module_path: .*linux-text.elf/a\\    module_path: boot():/boot/$asset" "$boot/limine/limine.conf"
done
