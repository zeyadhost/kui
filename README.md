# kui

**kui** (*kernel UI*) is a bare-metal x86_64 operating system kernel where **OpenUI Lang 1.0** is both the native Ring-0 UI runtime and the live kernel-patching format.

No Linux. No browser. No Electron. No DOM. Boot it in QEMU (UEFI or BIOS), prompt the OS, and watch OpenUI Lang stream directly over `/dev/ai0` (COM1 UART) to draw native Windows 95-style framebuffer windows, wire live hardware queries/syscalls, enable hardware drivers, and hot-load sandboxed Ring-0 `KuiVm` bytecode modules.

Built for [Burn The Chat](https://www.burnthechat.com/) (Track 03 · Wildcard).

## Architecture

```text
  OpenUI Gateway (https://api.thesys.dev/v1 · google/gemini-4-neon-free)
       │  SSE OpenUI Lang 1.0 stream
       ▼
  bridge/bridge.py  ──(UNIX socket ↔ COM1 0x3F8 /dev/ai0)──►  kui-kernel (Ring 0 x86_64)
                                                               ├── openui-core (no_std parser, $state, KuiVm)
                                                               ├── arch/       (GDT, IDT, 8259 PIC, 8254 PIT)
                                                               ├── drivers/    (COM1, PS/2 kbd+mouse, PCI, RTC, PC speaker)
                                                               ├── gfx/        (1280×720 framebuffer, 8×16 font, Win95 chrome & icons)
                                                               ├── ui/         (OpenUI Lang 1.0 native Win95 widget renderer)
                                                               └── os/         (compositor, Start menu, taskbar, VFS /apps/*.oui)
```

## Quick Start

### Prerequisites
- Rust (`rustup target add x86_64-unknown-none`)
- `qemu-system-x86_64`, `edk2-ovmf` (optional, UEFI), `xorriso`, `python3`

### Run with OpenUI Gateway (free `google/gemini-4-neon-free`)
```bash
export OPENUI_API_KEY="your-openui-gateway-key"
make run
```

### Run offline demo mode (no API key required)
```bash
make demo
```

### Run unit tests
```bash
make test
```

## Repository Layout

- `openui-core/` — Host-testable `no_std` + `alloc` OpenUI Lang 1.0 streaming parser, reactive evaluator, and Ring-0 `KuiVm` bytecode compiler/VM.
- `kernel/` — Bare-metal x86_64 Limine kernel (`kui-kernel`).
  - `src/arch/` — 64-bit GDT/IDT/ISR stubs, PIC, PIT, port I/O.
  - `src/drivers/` — UART COM1, PS/2 keyboard & mouse, PCI bus scan, CMOS RTC, PC speaker (`0x42`/`0x43`/`0x61`).
  - `src/mm/` — Limine HHDM physical memory + Ring-0 heap allocator.
  - `src/gfx/` — Double-buffered clipped framebuffer, crisp 8×16 bitmap font, native 16×16 & 32×32 Win95 pixel icons, 3D bevel chrome.
  - `src/ui/` — OpenUI Lang 1.0 native Win95 widget renderer.
  - `src/os/` — Desktop compositor, Start menu, taskbar, system tray, VFS `/apps/*.oui`, and `/dev/ai0` stream bridge.
- `bridge/` — Zero-dependency Python bridge between QEMU's COM1 socket and OpenUI Gateway.
- `scripts/` — ISO builder (`build-iso.sh`, auto-fetches Limine v9 binaries) and QEMU launcher (`run.sh`).

## License

MIT — see [LICENSE](LICENSE).
