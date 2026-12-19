#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

DATA_DISK="${KUI_DATA_DISK:-}"
if [ -n "$DATA_DISK" ] && { [ ! -f "$DATA_DISK" ] || [ ! -r "$DATA_DISK" ]; }; then
  echo "Invalid data disk: $DATA_DISK" >&2
  exit 1
fi

WIDGET_DISK="${KUI_WIDGET_DISK:-${XDG_DATA_HOME:-$HOME/.local/share}/kui/widgets.img}"
if [ -n "$DATA_DISK" ] && { [ "$DATA_DISK" -ef "$WIDGET_DISK" ] || [ "$DATA_DISK" -ef build/kui.iso ]; }; then
  echo "Select a separate data image, distinct from the state and boot disks." >&2
  exit 1
fi

./scripts/build-iso.sh

python3 - "$WIDGET_DISK" <<'PY'
import os
import sys
import tempfile
from pathlib import Path

disk = Path(sys.argv[1])
magic = b"kui-widget-state-v1\n"
legacy_size = 128 * 1024
setup_size = 256 * 1024
disk.parent.mkdir(parents=True, exist_ok=True)
if not disk.exists():
    with tempfile.NamedTemporaryFile(dir=disk.parent) as image:
        image.write(magic)
        image.truncate(setup_size)
        image.flush()
        os.fsync(image.fileno())
        try:
            os.link(image.name, disk)
        except FileExistsError:
            pass
if not disk.is_file() or disk.stat().st_size < legacy_size:
    sys.exit(f"Invalid widget disk: {disk}")
with disk.open("rb") as image:
    if image.read(len(magic)) != magic:
        sys.exit(f"Not a kui widget disk: {disk}")
if disk.stat().st_size < setup_size:
    with disk.open("r+b") as image:
        if os.fstat(image.fileno()).st_size < setup_size:
            image.truncate(setup_size)
            os.fsync(image.fileno())
PY

HOME_DISK="${KUI_HOME_DISK:-${XDG_DATA_HOME:-$HOME/.local/share}/kui/home.img}"
if [[ "$HOME_DISK" != off ]]; then
  python3 scripts/make-home.py "$HOME_DISK"
fi

SOCK="${KUI_SOCK:-/tmp/kui-ai.sock}"
rm -f "$SOCK"

OVMF="/usr/share/edk2/x64/OVMF_CODE.4m.fd"
if [ ! -f "$OVMF" ] && [ -f "/usr/share/OVMF/OVMF_CODE_4M.fd" ]; then
  OVMF="/usr/share/OVMF/OVMF_CODE_4M.fd"
elif [ ! -f "$OVMF" ] && [ -f "/usr/share/OVMF/OVMF_CODE.fd" ]; then
  OVMF="/usr/share/OVMF/OVMF_CODE.fd"
fi

# shellcheck disable=SC2054 # commas are inside QEMU option values
QEMU_ARGS=(
  -smp 4
  -m 512M
  -drive file=build/kui.iso,format=raw,if=none,id=boot,readonly=on,media=cdrom
  -device ide-cd,drive=boot,bus=ide.1,unit=0,bootindex=1
  -drive "file=${WIDGET_DISK//,/,,},format=raw,if=none,id=widget-state"
  -device ide-hd,drive=widget-state,bus=ide.0,unit=1,serial=kui-widget-state
  -vga std
  -nic user,model=e1000,id=kui-net
  -device qemu-xhci,id=xhci
  -device usb-hub,bus=xhci.0
  -serial "unix:${SOCK},server,nowait"
  -no-reboot
)

if [ -n "$DATA_DISK" ]; then
  case "${KUI_DATA_BUS:-atapi}" in
    virtio)
      # shellcheck disable=SC2054 # commas are inside QEMU option values
      QEMU_ARGS+=(-drive "file=${DATA_DISK//,/,,},format=raw,readonly=on,if=none,id=kui-data"
                  -device virtio-blk-pci,drive=kui-data,disable-legacy=on) ;;
    atapi)
      # shellcheck disable=SC2054 # commas are inside QEMU option values
      QEMU_ARGS+=(-drive "file=${DATA_DISK//,/,,},format=raw,readonly=on,if=none,id=kui-data,media=cdrom"
                  -device ide-cd,drive=kui-data,bus=ide.0,unit=0,serial=kui-data) ;;
    *) echo "KUI_DATA_BUS must be atapi or virtio" >&2; exit 1 ;;
  esac
fi

if [[ "$HOME_DISK" != off ]]; then
  # shellcheck disable=SC2054 # commas are inside QEMU option values
  QEMU_ARGS+=(-drive "file=${HOME_DISK//,/,,},format=raw,if=none,id=home" -device virtio-blk-pci,drive=home,serial=kui-home)
fi

if [[ -n "${KUI_IMPORT_DISK:-}" ]]; then
  # shellcheck disable=SC2054 # commas are inside QEMU option values
  QEMU_ARGS+=(-drive "file=${KUI_IMPORT_DISK//,/,,},format=raw,readonly=on,if=none,id=import" -device virtio-blk-pci,drive=import)
fi

if [ -n "${KUI_QMP_SOCK:-}" ]; then
  QEMU_ARGS+=(-qmp "unix:${KUI_QMP_SOCK},server=on,wait=off")
fi

HOST_QMP_DIR=""
unset KUI_HOST_QMP
if [ "${KUI_ENABLE_HOST_CONTROLS:-0}" = 1 ] && [ "${1:-}" != "--no-bridge" ]; then
  HOST_QMP_DIR="$(mktemp -d /tmp/kui-host.XXXXXXXX)"
  export KUI_HOST_QMP="$HOST_QMP_DIR/qmp.sock"
  QEMU_ARGS+=(-qmp "unix:${KUI_HOST_QMP},server=on,wait=off")
fi

if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
  QEMU_ARGS+=(-enable-kvm -cpu host)
fi

if [ -f "$OVMF" ]; then
  QEMU_ARGS+=(-drive "if=pflash,unit=0,format=raw,readonly=on,file=${OVMF}")
fi

if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "${XDG_RUNTIME_DIR}/pipewire-0" ]; then
  # shellcheck disable=SC2054 # commas are inside QEMU option values
  QEMU_ARGS+=(-audiodev pipewire,id=snd0 -device AC97,audiodev=snd0 -machine pcspk-audiodev=snd0)
elif [ -n "${DISPLAY:-}" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then
  # shellcheck disable=SC2054 # commas are inside QEMU option values
  QEMU_ARGS+=(-audiodev sdl,id=snd0 -device AC97,audiodev=snd0 -machine pcspk-audiodev=snd0)
else
  # shellcheck disable=SC2054 # commas are inside QEMU option values
  QEMU_ARGS+=(-audiodev none,id=snd0 -device AC97,audiodev=snd0)
fi

QEMU_ARGS+=(-device intel-hda -device hda-output,audiodev=snd0)

echo "==> Launching kui in QEMU..."
if [[ ${KUI_GPU:-auto} == on ]] || { [[ ${KUI_GPU:-auto} == auto ]] && command -v glslangValidator >/dev/null && compgen -G '/dev/dri/renderD*' >/dev/null; }; then
  python3 scripts/gpu_device.py "${QEMU_ARGS[@]}" &
else
  qemu-system-x86_64 "${QEMU_ARGS[@]}" &
fi
QEMU_PID=$!

cleanup() {
  kill "$QEMU_PID" 2>/dev/null || true
  rm -f -- "$SOCK"
  if [ -n "$HOST_QMP_DIR" ]; then
    rm -f -- "$KUI_HOST_QMP"
    rmdir -- "$HOST_QMP_DIR"
  fi
}
trap cleanup EXIT

if [ "${1:-}" != "--no-bridge" ]; then
  sleep 0.5
  python3 bridge/bridge.py "$@"
fi

wait "$QEMU_PID" 2>/dev/null || true
