#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [ ! -d "limine" ] || [ ! -f "limine/BOOTX64.EFI" ]; then
  echo "==> Cloning Limine v9 binary bootloader..."
  rm -rf limine
  git clone --depth=1 --branch=v9.x-binary https://github.com/limine-bootloader/limine.git limine
fi

echo "==> Building kui bare-metal x86_64 kernel..."

KERNEL_ELF="kernel/target/x86_64-unknown-none/release/kui-kernel"
ISO_ROOT="build/iso_root"
OUT_ISO="build/kui.iso"
features=()
if [[ ${KUI_WIFI_PROBE:-0} == 1 ]]; then
  [[ ${KUI_SELFTEST:-0} == 0 && ${KUI_GPU_PROFILE:-0} == 0 ]] || exit 2
  KUI_BUILD_SHA=$(git rev-parse --verify HEAD 2>/dev/null || echo unknown)
  if [[ $KUI_BUILD_SHA != unknown ]] && ! git diff --quiet HEAD --; then
    KUI_BUILD_SHA+=-dirty
  fi
  export KUI_BUILD_SHA
  ISO_ROOT=build/wifi-root
  OUT_ISO=build/kui-wifi.iso
  bash scripts/build-lab-tls.sh
  features=(--features lab-https --target-dir ../build/wifi-target)
  KERNEL_ELF=build/wifi-target/x86_64-unknown-none/release/kui-kernel
  python3 - <<'VERIFY'
import hashlib, json, pathlib
root = pathlib.Path('assets/firmware/iwl8260')
pin = json.loads((root/'source.json').read_text())
blob = (root/pin['file']).read_bytes()
if len(blob) != pin['bytes'] or hashlib.sha256(blob).hexdigest() != pin['sha256']:
    raise SystemExit('Intel 8260 firmware does not match source.json')
VERIFY
fi
if [[ ${KUI_SELFTEST:-0} == 1 ]]; then
  ISO_ROOT=build/check-root
  OUT_ISO=build/kui-check.iso
  features=(--features selftest --target-dir ../build/check-target)
  KERNEL_ELF=build/check-target/x86_64-unknown-none/release/kui-kernel
fi
if [[ ${KUI_GPU_PROFILE:-0} == 1 ]]; then
  features+=(--features gpu-profile)
fi
(cd kernel && cargo build --release --locked "${features[@]}")

rm -rf "$ISO_ROOT"
mkdir -p "$ISO_ROOT/boot/limine" "$ISO_ROOT/EFI/BOOT"

cp "$KERNEL_ELF" "$ISO_ROOT/boot/kui-kernel"
cp assets/terminal-LICENSES "$ISO_ROOT/"
build_program() {
  cc -Os -march=x86-64 -mno-avx -mgeneral-regs-only -fno-builtin -fno-stack-protector -fno-pie \
    -fno-asynchronous-unwind-tables -nostdlib -static -no-pie -Wl,-z,separate-code \
    "${@:2}" -o "$ISO_ROOT/boot/$1.elf" "scripts/$1.c"
}
if [ -n "${KUI_LINUX_ELF:-}" ]; then
  cp -- "$KUI_LINUX_ELF" "$ISO_ROOT/boot/linux-demo.elf"
else
  build_program linux-demo
fi
bash scripts/build-tools.sh
bash scripts/build-python.sh
cp build/python/python3 "$ISO_ROOT/boot/python3.elf"
cp build/python/python311.zip "$ISO_ROOT/boot/python311.zip"
cp build/python/python-os.py "$ISO_ROOT/boot/python-os.py"
bash scripts/gpu-assets.sh
bash scripts/build-doom.sh "$ISO_ROOT/boot/doom.elf"
for app in audio files paint resolve glmark2 x11-server; do
  build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
    -o "$ISO_ROOT/boot/$app.elf" "userspace/$app.c" -lm
done
build/tools/sdk/bin/musl-gcc -O3 -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -o "$ISO_ROOT/boot/openui3d.elf" userspace/openui3d.c -lm
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -o "$ISO_ROOT/boot/df.elf" userspace/kui-tools.c
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -Ibuild/tools/bearssl-0.6/inc -o "$ISO_ROOT/boot/pkg.elf" userspace/pkg.c build/tools/bearssl-0.6/build/libbearssl.a
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -Ibuild/tools/bearssl-0.6/inc -o "$ISO_ROOT/boot/fetch.elf" userspace/fetch.c build/tools/bearssl-0.6/build/libbearssl.a
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -Ibuild/tools/bearssl-0.6/inc -o "$ISO_ROOT/boot/monid.elf" userspace/monid.c build/tools/bearssl-0.6/build/libbearssl.a
rustc --edition=2021 --crate-type staticlib --target x86_64-unknown-none -C panic=abort \
  -C opt-level=s -C relocation-model=static -C lto=fat userspace/print/main.rs -o build/libprint.a
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code,--gc-sections -s \
  -o "$ISO_ROOT/boot/print.elf" userspace/print/socket.c build/libprint.a
python3 scripts/gateway-prompt.py >build/gateway-prompt.h
build/tools/sdk/bin/musl-gcc -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code \
  -Ibuild/tools/bearssl-0.6/inc -Ibuild -o "$ISO_ROOT/boot/gateway.elf" userspace/gateway.c build/tools/bearssl-0.6/build/libbearssl.a
cp build/tools/busybox "$ISO_ROOT/boot/busybox.elf"
cp build/tools/tcc "$ISO_ROOT/boot/tcc.elf"
cp build/tools/dropbear "$ISO_ROOT/boot/dropbear.elf"
cp build/tools/dropbearkey "$ISO_ROOT/boot/dropbearkey.elf"
cp build/tools/scp "$ISO_ROOT/boot/scp.elf"
cp build/tools/mg "$ISO_ROOT/boot/emacs.elf"
python3 scripts/pack-sdk.py "$ISO_ROOT/boot/sdk.bin"
if [[ ${KUI_SELFTEST:-0} == 0 ]]; then
  bash scripts/build-emacs-gui.sh
  cp build/x11/xdemo "$ISO_ROOT/boot/xdemo.elf"
  if [[ -f build/emacs/emacs && -f build/emacs/emacs.pdmp ]]; then
    python3 scripts/pack-emacs.py build/emacs/emacs build/emacs/emacs.pdmp build/emacs-src "$ISO_ROOT/boot/emacs.bin"
  fi
fi
mkdir -p "$ISO_ROOT/userspace-source"
cp build/gpu/glmark.tar.gz userspace/{glmark2.c,kui3d.h} scripts/{glmark_mesh.py,gpu-assets.sh,build-gpu.sh} "$ISO_ROOT/userspace-source/"
cp -r gpu "$ISO_ROOT/userspace-source/"
cp build/tools/{busybox.tar.bz2,musl.tar.gz,tcc.tar.bz2,mg-7.3.tar.gz} scripts/build-tools.sh scripts/build-python.sh scripts/pack-sdk.py userspace/{hello.c,paint.c,kui.h,compact-ui.h,files-font.h,openui3d.c,openui3d_lang.h,openui3d_render.h,x11-server.c,x11font.h,x11colors.h} "$ISO_ROOT/userspace-source/"
cp build/tools/{bearssl.tar.gz,cacert-2026-12-03.pem} userspace/{fetch.c,https.h,esp_at.h,monid.c,monid.h,reddit.h,desk-tools.h,resolve.c,gateway.c,pair.h,gateway-json.h,gateway-stream.h,kui-tools.c} build/gateway-prompt.h "$ISO_ROOT/userspace-source/"
cp assets/Wat-LICENSE "$ISO_ROOT/userspace-source/"
cp -r userspace/mg "$ISO_ROOT/userspace-source/"
cp build/tools/bearssl-0.6/LICENSE.txt "$ISO_ROOT/userspace-source/bearssl-LICENSE"
if [[ ${KUI_WIFI_PROBE:-0} == 1 ]]; then cp assets/smoltcp-LICENSE "$ISO_ROOT/userspace-source/"; fi
cp build/tools/musl-1.2.5/COPYRIGHT "$ISO_ROOT/userspace-source/musl-COPYRIGHT"
cp build/tools/busybox-1.36.1/{LICENSE,.config} "$ISO_ROOT/userspace-source/"
cp build/tools/tcc-0.9.27/COPYING "$ISO_ROOT/userspace-source/tcc-COPYING"
cp build/python/{Python-LICENSE,zlib-LICENSE,expat-LICENSE,mpdecimal-LICENSE,blake2-LICENSE,sha3-LICENSE} "$ISO_ROOT/userspace-source/"
cp build/tools/dropbear.tar.bz2 userspace/dropbear-localoptions.h "$ISO_ROOT/userspace-source/"
cp build/tools/dropbear-2026.95/LICENSE "$ISO_ROOT/userspace-source/dropbear-LICENSE"
mkdir -p "$ISO_ROOT/userspace-source/x11-licenses"
for package in emacs-30.1 ncurses-6.5 libX11-1.8.12 libxcb-1.17.0 xcb-proto-1.17.0 libXau-1.0.12 libXdmcp-1.1.5 libXext-1.3.6 libICE-1.1.2 libSM-1.2.6 libXt-1.3.1 libXmu-1.2.1 libXpm-3.5.17 libXaw-1.0.16 xtrans-1.6.0 pkgconf-2.3.0; do
  if [[ -f "build/x11/src/$package/COPYING" ]]; then
    cp "build/x11/src/$package/COPYING" "$ISO_ROOT/userspace-source/x11-licenses/$package-COPYING"
  fi
done
for license in build/x11/src/xorgproto-2024.1/COPYING-*; do
  [[ -f "$license" ]] && cp "$license" "$ISO_ROOT/userspace-source/x11-licenses/xorgproto-${license##*/}"
done
build_program linux-text
build_program compositor
build_program linux-cat
build_program linux-echo
build_program linux-sleep
build_program linux-netcheck
build_program linux-edit
build_program linux-supervise
rustc --edition=2021 --target x86_64-unknown-none -C panic=abort -C opt-level=s -C relocation-model=static -C link-arg=-zseparate-code -C strip=symbols userspace/sh/main.rs -o "$ISO_ROOT/boot/sh.elf"
cp assets/icons/kui-icons.rgba "$ISO_ROOT/boot/"
python3 scripts/pack-se98.py "$ISO_ROOT/boot/se98.rgba"
echo "7794f0b6abe5fcd9c6f47035dafe2199f30a6e7d230bd5a53fbf8005a60e5911  assets/firmware/mtl/mtl_guc_70.bin" | sha256sum --check --status
cp assets/firmware/mtl/mtl_guc_70.bin "$ISO_ROOT/boot/"
mkdir -p "$ISO_ROOT/firmware-source"
cp assets/firmware/mtl/{LICENSE.i915,source.json} "$ISO_ROOT/firmware-source/"
mkdir -p "$ISO_ROOT/icon-source/assets" "$ISO_ROOT/icon-source/scripts"
cp -r assets/icons "$ISO_ROOT/icon-source/assets/"
cp assets/logo.svg "$ISO_ROOT/icon-source/assets/"
cp scripts/{pack-icons,pack-se98}.py "$ISO_ROOT/icon-source/scripts/"
cp LICENSE Makefile "$ISO_ROOT/icon-source/"
mkdir -p "$ISO_ROOT/font-source/assets/fonts/compact-ui" "$ISO_ROOT/font-source/scripts"
cp assets/fonts/compact-ui/{OFL.txt,source.json} "$ISO_ROOT/font-source/assets/fonts/compact-ui/"
mkdir -p "$ISO_ROOT/font-source/assets/fonts/helvetica"
cp assets/fonts/helvetica/{COPYING,source.json} "$ISO_ROOT/font-source/assets/fonts/helvetica/"
mkdir -p "$ISO_ROOT/font-source/assets/fonts/terminal"
cp assets/fonts/terminal/OFL.txt "$ISO_ROOT/font-source/assets/fonts/terminal/"
cp -r assets/fonts/terminus "$ISO_ROOT/font-source/assets/fonts/"
mkdir -p "$ISO_ROOT/font-source/assets/fonts/wat"
cp assets/fonts/wat/* "$ISO_ROOT/font-source/assets/fonts/wat/"
cp scripts/pack-terminus.py scripts/pack-terminal-font.py scripts/pack-ui-font.py scripts/pack-wat-font.py "$ISO_ROOT/font-source/scripts/"
cp kernel/limine.conf "$ISO_ROOT/boot/limine/limine.conf"
sed -i '/module_path: .*bin.tar/a\    module_path: boot():/boot/python-os.py\n    module_path: boot():/boot/python311.zip' "$ISO_ROOT/boot/limine/limine.conf"
if [[ ${KUI_WIFI_PROBE:-0} == 1 ]]; then
  mkdir -p "$ISO_ROOT/firmware-source/iwl8260"
  cp assets/firmware/iwl8260/{LICENCE.iwlwifi_firmware,source.json} "$ISO_ROOT/firmware-source/iwl8260/"
  # Keep the two original entries inert. Only the third selects the probe.
  cat >> "$ISO_ROOT/boot/limine/limine.conf" <<'ENTRY'

/kui (8260 probe)
    cmdline: intel-wifi=probe
ENTRY
  sed -n '0,/^\/kui /d; /^$/q; p' kernel/limine.conf >> "$ISO_ROOT/boot/limine/limine.conf"
  sed -i 's/^timeout: .*/timeout: 15/' "$ISO_ROOT/boot/limine/limine.conf"
fi
bash scripts/build-dynamic.sh "$ISO_ROOT"
if [[ ${KUI_SELFTEST:-0} == 1 ]]; then
  build_program linux-supervise -DKUI_SELFTEST
  build_tools=build/tools/sdk/bin/musl-gcc
  "$build_tools" -Os -march=x86-64 -mno-avx -static -fno-pie -no-pie -Wl,-z,separate-code -o "$ISO_ROOT/boot/musl-probe.elf" scripts/musl-probe.c
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/musl-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  build_program file-probe
  build_program lifecycle-probe
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/lifecycle-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  build_program pipe-probe
  build_program tty-probe
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/tty-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/pipe-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/file-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  as --64 -o build/memory-probe.o scripts/memory-probe.S
  ld -m elf_x86_64 -static -o "$ISO_ROOT/boot/memory-probe.elf" build/memory-probe.o
  sed -i '/module_path: .*linux-text.elf/a\    module_path: boot():/boot/memory-probe.elf' "$ISO_ROOT/boot/limine/limine.conf"
  sed -i '/module_path: .*emacs.bin/d' "$ISO_ROOT/boot/limine/limine.conf"
fi
python3 scripts/pack-bin.py "$ISO_ROOT/boot"
cp limine/limine-bios.sys "$ISO_ROOT/boot/limine/"
cp limine/limine-bios-cd.bin "$ISO_ROOT/boot/limine/"
cp limine/limine-uefi-cd.bin "$ISO_ROOT/boot/limine/"
cp limine/BOOTX64.EFI "$ISO_ROOT/EFI/BOOT/"

echo "==> Creating bootable UEFI + BIOS ISO ($OUT_ISO)..."
# Keep standalone programs for fixture repacks. Only boot/bin.tar needs them on-disc.
xorriso -as mkisofs \
  -m print.elf -m doom.elf \
  -m python3.elf \
  -R -r -J \
  -b boot/limine/limine-bios-cd.bin \
  -no-emul-boot -boot-load-size 4 -boot-info-table \
  --efi-boot boot/limine/limine-uefi-cd.bin \
  -efi-boot-part --efi-boot-image --protective-msdos-label \
  "$ISO_ROOT" -o "$OUT_ISO" >/dev/null 2>&1

# El Torito handles optical boot. Install the legacy disk boot stages
# into this ISO as well, preserving the EFI partition for USB boot.
cc -O2 limine/limine.c -o "$OUT_ISO.limine"
"$OUT_ISO.limine" bios-install --quiet --no-gpt-to-mbr-isohybrid-conversion "$OUT_ISO"
rm -f "$OUT_ISO.limine"

echo "==> Built $OUT_ISO ($(du -h "$OUT_ISO" | cut -f1))"
