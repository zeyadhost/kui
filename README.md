# kui

`kui` is a small x86_64 kernel written in Rust that draws its desktop directly to a linear framebuffer using OpenUI Lang 1.0.

When you type a request into the Run window, the kernel sends it over COM1 (`0x3F8`) to a host bridge talking to OpenUI Gateway. The streamed OpenUI Lang response creates windows, wires controls to kernel queries and syscalls (memory stats, PCI devices, PIT timer, PC speaker), changes the palette, or compiles and loads small bytecode modules into the kernel VM. Saved apps live in `/apps/*.oui` and reopen locally without calling the model again.

Built for [Burn The Chat](https://www.burnthechat.com/) (Wildcard track).

## Running it

You need Rust with the `x86_64-unknown-none` target, QEMU, `xorriso`, Python 3, and OVMF (optional, for UEFI boot).

```bash
rustup target add x86_64-unknown-none
```

With an OpenUI Gateway key (uses `google/gemini-4-neon-free` on `https://api.thesys.dev/v1` by default):

```bash
OPENUI_API_KEY="your-key" make run
```

Without a key (streams local OpenUI Lang examples over the same serial protocol):

```bash
make demo
```

To run the parser, evaluator, and VM tests on the host:

```bash
make test
```

## Layout

- `openui-core/` is a `no_std` crate containing the streaming OpenUI Lang 1.0 parser, reactive `$state` evaluator, and the sandboxed `KuiVm` bytecode engine.
- `kernel/` is the Limine x86_64 kernel:
  - `src/arch/` handles GDT/IDT/ISR stubs, 8259 PIC, 8254 PIT, and port I/O.
  - `src/drivers/` drives COM1 UART, PS/2 keyboard and mouse, PCI bus enumeration, CMOS RTC, and the PC speaker (`0x42`/`0x43`/`0x61`).
  - `src/mm/` sets up the heap from Limine's memory map and HHDM.
  - `src/gfx/` draws the 1280x720 framebuffer, 8x16 bitmap font, 16x16 and 32x32 icons, and Win95-style window chrome.
  - `src/ui/` maps OpenUI Lang nodes to native framebuffer widgets.
  - `src/os/` runs the window manager, taskbar, Start menu, Run dialog, stream console, and in-memory `/apps` store.
- `bridge/bridge.py` connects QEMU's COM1 UNIX socket to OpenUI Gateway using only the Python standard library.
- `scripts/` builds the bootable UEFI/BIOS ISO (fetching Limine v9 binaries automatically) and starts QEMU.

## License

MIT. See [LICENSE](LICENSE).
