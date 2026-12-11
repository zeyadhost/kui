#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

./scripts/build-iso.sh

SOCK="${KUI_SOCK:-/tmp/kui-ai.sock}"
rm -f "$SOCK"

OVMF="/usr/share/edk2/x64/OVMF_CODE.4m.fd"
if [ ! -f "$OVMF" ] && [ -f "/usr/share/OVMF/OVMF_CODE_4M.fd" ]; then
  OVMF="/usr/share/OVMF/OVMF_CODE_4M.fd"
elif [ ! -f "$OVMF" ] && [ -f "/usr/share/OVMF/OVMF_CODE.fd" ]; then
  OVMF="/usr/share/OVMF/OVMF_CODE.fd"
fi

QEMU_ARGS=(
  -smp 4
  -m 512M
  -cdrom build/kui.iso
  -vga std
  -nic user,model=e1000
  -device qemu-xhci,id=xhci
  -device usb-hub,bus=xhci.0
  -serial "unix:${SOCK},server,nowait"
  -no-reboot
)

if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
  QEMU_ARGS+=(-enable-kvm -cpu host)
fi

if [ -f "$OVMF" ]; then
  QEMU_ARGS+=(-drive "if=pflash,unit=0,format=raw,readonly=on,file=${OVMF}")
fi

if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "${XDG_RUNTIME_DIR}/pipewire-0" ]; then
  QEMU_ARGS+=(-audiodev pipewire,id=snd0 -device AC97,audiodev=snd0 -machine pcspk-audiodev=snd0)
elif [ -n "${DISPLAY:-}" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then
  QEMU_ARGS+=(-audiodev sdl,id=snd0 -device AC97,audiodev=snd0 -machine pcspk-audiodev=snd0)
else
  QEMU_ARGS+=(-audiodev none,id=snd0 -device AC97,audiodev=snd0)
fi

echo "==> Launching kui in QEMU..."
qemu-system-x86_64 "${QEMU_ARGS[@]}" &
QEMU_PID=$!

trap 'kill "$QEMU_PID" 2>/dev/null || true; rm -f "$SOCK"' EXIT

sleep 0.5
python3 bridge/bridge.py "$@"

wait "$QEMU_PID" 2>/dev/null || true
