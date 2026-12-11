<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

`kui` is a small x86_64 kernel written in Rust that draws its desktop directly to a linear framebuffer using OpenUI Lang 1.0.

When you type a request into the Run window, the kernel sends it over COM1 (`0x3F8`) to a host bridge talking to OpenUI Gateway. The streamed OpenUI Lang response creates windows, wires controls to kernel queries and syscalls (memory, Ring-3 processes, e1000 network, PCI devices, PIT timer, AC97 audio), changes the palette, or compiles and loads small bytecode modules into the kernel VM. Saved apps live in `/apps/*.oui` and reopen locally without calling the model again.

## What's in the kernel

- **Ring-3 userspace and preemptive multitasking (`kernel/src/task/`, `kernel/src/arch/gdt_idt.rs`):** 64-bit GDT with TSS and user code/data segments, isolated per-process 4-level CR3 page tables, IRQ0 preemptive round-robin context switching, `int 0x80` syscall gate (`write`, `yield`, `getpid`, `ticks`, `beep`, `exit`), and user-fault isolation.
- **Native networking (`kernel/src/drivers/e1000.rs`, `kernel/src/net/`):** Intel 82540EM (`e1000`) DMA driver with Ethernet II, ARP, IPv4, ICMP ping, UDP, DHCPv4 client, DNS A-record lookup, and a minimal TCP/HTTP client.
- **SMP, USB xHCI, and AC97 audio (`kernel/src/arch/smp.rs`, `kernel/src/drivers/{xhci,ac97}.rs`):** Limine multi-core AP bootstrap, PCI USB 3.0 xHCI host controller setup and root-hub port detection, and Intel ICH AC97 48 kHz 16-bit stereo PCM audio synthesis over DMA (with PC speaker fallback).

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

### Taskbar widgets

With the gateway connected, enter “Put a live network packet counter beside the clock” in **Run**. Then ask it to show memory in the same widget or to undo the last edit. In `make demo`, enter `/widget`, `/widget memory`, and `/widget undo` in that order. The **Widgets** tab in **System** shows installed IDs, live values, and revisions.

A widget response starts with `TaskbarWidget(id, revision, label, value)`. Use revision `0` to install a new ID and the current revision to update it. This definition shows incoming packets.

```text
root = TaskbarWidget("activity", 0, "Net", net.rx + " RX")
net = Query("sys.net", {}, {rx: 0})
```

`UndoWidget(id, revision)` restores a previous definition. Undoing the first install removes it while that revision is in history. A widget can read live system data, and its definition takes effect after the complete response passes validation. Apps can reuse a widget's current value with `Query("sys.widget", {id: "activity"}, {value: "--"})`.

The QEMU launcher keeps up to three widgets and four undo steps per widget on a dedicated disk image at `$XDG_DATA_HOME/kui/widgets.img` or `~/.local/share/kui/widgets.img`. Set `KUI_WIDGET_DISK` to use another image. The kernel loads widgets at startup and falls back to the previous valid save if the latest one is incomplete. Widgets use RAM when there is no widget disk attached.

To try reboot recovery, install and update the demo widget, close QEMU, and run `./scripts/run.sh --no-bridge`. The updated widget appears at boot. Enter `/widget undo activity` in **Run** to restore the previous definition without a bridge.

### Desktop themes

Ask OpenUI to change the desktop colors, or enter `/theme` or `/theme dusk` in **Run** with `make demo`. The desktop previews the new colors after the reply is complete. Choose **Keep** to save the theme or **Revert** to return to the previous colors. Enter and Escape also work in the preview.

A theme reply is a single `DesktopTheme(name, desktop, surface, accent, text)` statement with four `#RRGGBB` colors. Kept themes and their last four undo steps survive a reboot on the same desktop state disk as widgets. In **Run**, `/theme undo` restores the previous saved theme and `/theme reset` restores Classic. Both commands work with `./scripts/run.sh --no-bridge`.

### Installed desktop apps

Start `make demo` and choose **Start → Examples**, or enter the slash commands in **Run**. With the OpenUI Gateway connected, you can also ask to install Room Mixer or to watch the network link. The desktop opens a preview with **Keep** and **Revert**. Confirm an install to add its icon to the desktop and Start menu.

**Room Mixer**

1. Enter `/room mixer` and choose **Keep**. Move **Output Level** to change the guest AC’97 volume. **Play Chord** in **System** gives you a sound to check the level.
2. Enter `/app edit room-mixer add a balance slider`. The preview shows the new slider next to the saved output setting. Choose **Keep**, then try the balance control.
3. Reboot with `./scripts/run.sh --no-bridge`. Reopen Room Mixer from the desktop or enter `/app open room-mixer`. To return to the previous layout while keeping the output level, enter `/app undo room-mixer`.

**Network Watch**

1. Enter `/network watch` and choose **Keep**. Close its window. The link indicator by the clock stays visible, and the kernel records link changes in the background. Click the indicator to reopen the log.
2. Enter `/app edit network-watch show downtime in minutes` and choose **Keep**. The log shows the last ten events. A reconnect includes the downtime if the kernel observed the disconnect in the same boot.
3. Reboot with `./scripts/run.sh --no-bridge`. The saved log and link indicator return, and recording continues without OpenUI. Enter `/app remove network-watch` to stop recording, remove the indicator, and clear the log.

To generate a real link change in QEMU, launch with `KUI_QMP_SOCK=/tmp/kui-qmp.sock make demo`, connect a QMP client to the socket, and send these commands. Leave the link down for at least a second before bringing it back up. The same environment variable works with `./scripts/run.sh --no-bridge`.

```json
{"execute":"qmp_capabilities"}
{"execute":"set_link","arguments":{"name":"kui-net","up":false}}
{"execute":"set_link","arguments":{"name":"kui-net","up":true}}
```

The gateway sends one `DesktopApp` statement per install or edit. An install uses revision `0`. Edits use the current revision and get the saved definition when you use `/app edit ID …`. The app journal keeps layouts, up to four undo steps per app, mixer settings, and Network Watch’s log on the same desktop state disk as widgets and themes.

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
