<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

`kui` is a small x86_64 kernel written in Rust. It draws a desktop directly to a linear framebuffer and uses OpenUI Lang 1.0 to describe windows and controls.

Open **Run** and ask for a network meter or a new desktop palette. The kernel sends your request over COM1 (`0x3F8`) to a host bridge, which streams the OpenUI Gateway reply back to the guest. A window can read memory stats, list PCI devices, or show e1000 network traffic. Its controls can call kernel syscalls to start a Ring-3 process, change the kernel timer rate, or play sound through AC97. The kernel can compile small bytecode modules from a reply and load them into its VM. Apps saved under `/apps/*.oui` reopen locally. The desktop state disk keeps installed app definitions across boots.

Built for the Wildcard track at [Burn The Chat](https://www.burnthechat.com/).

## Running it

Install Rust with the `x86_64-unknown-none` target, QEMU, `xorriso`, Python 3, GNU binutils, and a C compiler. You can add OVMF for UEFI boot.

```bash
rustup target add x86_64-unknown-none
```

Demo mode streams local OpenUI Lang examples over the same serial connection as the live bridge. It runs without a gateway key.

```bash
make demo
```

For live prompts, run with an OpenUI Gateway key. The bridge defaults to `google/gemini-4-neon-free` at `https://api.thesys.dev/v1`.

```bash
read -rsp 'OpenUI key: ' KUI_KEY
OPENUI_API_KEY="$KUI_KEY" make run
unset KUI_KEY
```

Set the key on the QEMU host. The gateway bridge owns the connection and uses the key for its HTTPS requests. A bare-metal boot without a COM1 bridge runs local apps. **Start → Gateway setup** shows the current connection and the host commands.

### Start menu

Click **Start** or tap either **Super** key. Use the arrow keys and Enter to open an item, and Escape to go back. **About kui** shows the CPU, RAM, display, active timer, battery reading, and touchpad status. **Power** offers **Shut down**, **Restart**, and **Restart desktop**. Confirm a machine power action with its button or press **Y**.

The ISO loads the Papirus desktop and tray artwork from a separate boot module.
`make icons` exports the 16 px and 32 px PNG pack. [Icon sources and licenses](assets/icons/README.md)

Compact is the default desktop. Choose **kui (Classic desktop)** in Limine for
the original chrome, controls, and bitmap font, or add `chrome=classic` to an
existing kui boot entry's command line. See [DESIGN.md](DESIGN.md) for the
desktop conventions and [CHANGELOG.md](CHANGELOG.md) for user-visible changes.

### Taskbar widgets

In `make demo`, enter `/widget` in **Run** to put a network packet counter next to the clock. Follow it with `/widget memory` to show memory usage in the same spot, then `/widget undo` to bring back the counter. With the gateway connected, try "Put a live network packet counter beside the clock" and ask for the same edits in plain language. The **Widgets** tab in **System** shows each widget's ID, current value, and revision.

A widget reply starts with `TaskbarWidget(id, revision, label, value)`. Use revision `0` for a new ID and the current revision for an update. For example, this widget displays the receive count.

```text
root = TaskbarWidget("activity", 0, "Net", net.rx + " RX")
net = Query("sys.net", {}, {rx: 0})
```

The kernel validates the whole reply before a widget goes live. `UndoWidget(id, revision)` restores the previous definition. If the first install is still in the history, undoing it removes the widget. Apps can read a widget's current value with `Query("sys.widget", {id: "activity"}, {value: "--"})`.

The QEMU disk holds up to three widgets and four undo steps per widget. It lives at `$XDG_DATA_HOME/kui/widgets.img` or `~/.local/share/kui/widgets.img`. Set `KUI_WIDGET_DISK` to use a separate image. The kernel reads the disk at boot and falls back to the last valid save if a write was interrupted. Without the disk, widgets last until shutdown.

To check that a widget survives reboot, install and update the demo widget, close QEMU, and boot with `./scripts/run.sh --no-bridge`. The updated widget should be beside the clock. Enter `/widget undo activity` in **Run** to restore the previous version offline.

### Desktop setups

In `make demo`, choose **Start → Examples → Audio Workspace** or enter `/setup audio` in **Run**. Review the Dusk palette, Room Mixer with a balance slider, and the network counter that will sit beside the clock. Choose **Keep** to apply and save all three together, or **Revert** to back out.

With the gateway connected, try “Set up an audio workspace. Use the Dusk theme, install Room Mixer with a balance slider, and put network activity by the clock.”

Boot with `./scripts/run.sh --no-bridge` to try the saved setup offline. **Start → Undo Desktop Setup** or `/setup undo` restores the previous theme, app layout, and widget. Other apps, widgets, and compatible mixer settings stay in place. If you edit one of the setup’s definitions on its own afterward, kui cancels the grouped undo to protect that edit.

### Desktop themes

Try `/theme` or `/theme dusk` in **Run** with `make demo`, or ask OpenUI for a palette with the gateway connected. Once the reply finishes, the desktop previews the colors. Choose **Keep** or press Enter to save them. **Revert** and Escape bring back the previous palette.

A theme reply has one `DesktopTheme(name, desktop, surface, accent, text)` statement with four `#RRGGBB` colors. The desktop state disk holds the active theme and up to four undo steps. Use `/theme undo` to go back one step or `/theme reset` to return to Classic. Both commands work with `./scripts/run.sh --no-bridge`.

### Installed desktop apps

Run `make demo` and open **Examples** from **Start**, or enter the commands below in **Run**. With the gateway connected, you can ask for Room Mixer or a network link monitor in plain language. Review the preview and choose **Keep** to add the app to the desktop and Start menu. Use **Revert** to close the preview.

#### Room Mixer

1. Enter `/room mixer` and choose **Keep**. Move **Output Level** to set the guest's AC97 volume. Use **Play Chord** in **System** to hear the difference.
2. Enter `/app edit room-mixer add a balance slider`. The preview shows the new slider and your saved output level. Keep the edit to use the balance control.
3. Boot with `./scripts/run.sh --no-bridge` and reopen the mixer from the desktop or with `/app open room-mixer`. Run `/app undo room-mixer` to remove the balance slider while keeping the volume you set.

#### Network Watch

1. Enter `/network watch` and choose **Keep**. Close the window. The kernel keeps logging link changes, and you can reopen the log by clicking the link indicator beside the clock.
2. Enter `/app edit network-watch show downtime in minutes` and choose **Keep**. The log shows the last ten transitions. A reconnect has a downtime value if the kernel saw the disconnect during the same boot.
3. Boot with `./scripts/run.sh --no-bridge` to check that the indicator and log come back and recording resumes. Use `/app remove network-watch` to stop recording, remove the indicator, and clear the log.

To toggle the link yourself, start QEMU with `KUI_QMP_SOCK=/tmp/kui-qmp.sock make demo` and connect a QMP client to the socket. Wait at least a second between the disconnect and reconnect commands. The socket option also works with `./scripts/run.sh --no-bridge`.

```json
{"execute":"qmp_capabilities"}
{"execute":"set_link","arguments":{"name":"kui-net","up":false}}
{"execute":"set_link","arguments":{"name":"kui-net","up":true}}
```

The gateway returns one `DesktopApp` statement for an install or edit. Installs start at revision `0`. When you use `/app edit ID …`, the gateway gets the current revision and saved layout. The app journal shares the desktop state disk with themes and widgets. It stores layouts, up to four undo steps per app, mixer settings, and the Network Watch log.

### Restart the desktop and inspect events

Press **F5**, choose **Start → Power → Restart desktop**, or enter `/shell restart` in **Run**. The shell rebuilds its windows, menus, and input state. The scheduler, drivers, and background services keep running, and your installed apps and settings stay available. A restart closes unconfirmed previews and discards any reply that was in flight.

Open **Event Recorder** from **Start** or enter `/events`. The kernel keeps the most recent 64 events from this boot, including shell restarts, network link changes, app and theme changes, process actions, and approved system changes. Use the filters to find the events you want. The recorder keeps running when you close the window or restart the desktop.

### Native Stopwatch

In `make demo`, enter `/stopwatch`, choose **Keep**, and click **Start**. A Ring-3 process reads the kernel's monotonic clock. Close the window or restart the shell, then reopen Stopwatch. You'll see the same timer running. Try `/app edit stopwatch rename the controls` while it runs. The front end persists on disk, and the timer runs for the current boot.

### Desktop rules

- With Stopwatch running, enter `/protect stopwatch` and choose **Keep**. **Test crash** makes the stopwatch process execute `ud2`. The kernel relaunches it under a new PID from the last elapsed-time report. **Event Recorder** shows the fault and recovery.
- Enter `/workspace offline` and choose **Keep**, then close Offline Desk. Drop the QEMU Ethernet link using the QMP command above. The desktop switches to the saved offline palette and opens the link log. Reconnect to get the previous palette back.

Both rules stay on the desktop state disk. With the gateway connected, ask “If this stopwatch crashes, bring it back where it left off” or “When Ethernet drops, open an offline workspace. Restore my desktop when it comes back.”

### Run a Linux executable

Enter `/linux` to run the bundled Linux x86-64 ELF in Ring 3. The window shows up to 1 KiB of captured output and the exit status. The example builds with GNU `as` and `ld` and runs unchanged on Linux.

Enter `/linux tools` in `make demo` and choose **Keep**. Type into **Standard input**, then choose **Count words**, **Uppercase**, or **Reverse**. Each button passes an argument and your text to the same static Linux ELF and shows its output, PID, and exit status. The panel stays installed when the bridge shuts down or kui reboots.

With a live gateway, ask “Make a Linux text panel with Uppercase and Word count.” OpenUI chooses and labels the controls. kui validates the reply before it offers **Keep**.

To boot with your own executable, use `KUI_LINUX_ELF=/absolute/path/to/program ./scripts/run.sh --no-bridge`. Bring a small, static, non-PIE `ET_EXEC` binary with loadable segments on separate pages. The ABI supports startup arguments, `read` from a bounded stdin buffer, `write` to stdout or stderr, `getpid`, `exit`, and `exit_group`. This is a first step for freestanding Linux CLI programs. Floating-point and SIMD context switching, dynamic linking, libc startup, and a Linux filesystem ABI are still ahead.

To give that executable a stdin panel, start with `KUI_LINUX_ELF` set and run `make demo`. Enter `/linux program` and keep the preview, or ask the live gateway for a panel for your boot-loaded ELF. The generated control runs the file you supplied at boot.

[Wildcard demo runbook](docs/wildcard-demo.md)

### Review OpenUI system changes

In `make demo`, enter `/timer 250` to request a kernel timer rate change. **Keep** applies it and **Revert** discards it. Use `/timer 100` to restore the default rate.

Start with `KUI_ENABLE_HOST_CONTROLS=1 make demo` to let the host bridge control this VM's virtual Ethernet link. Enter `/cable disconnect` and choose **Keep**. QEMU takes the link down. Network Watch records the guest's link change, and Event Recorder lists it separately from the host's acknowledgement. Enter `/cable connect` and confirm to bring it back up. The bridge sends these requests through a private QMP socket and reports whether QEMU is using KVM or TCG.

Run the parser, evaluator, and VM tests on the host.

```bash
make test
```

## What's in the kernel

The scheduler gives each Ring-3 process its own four-level page tables, switches CR3 on context switches, and preempts processes in round-robin order on IRQ0. A 64-bit GDT holds the user code and data segments, and the TSS supplies the kernel stack for privilege transitions. The native `int 0x80` gate handles `write`, `yield`, `getpid`, `ticks`, `beep`, and `exit`. User faults stay with the process that caused them. See `kernel/src/task/` and `kernel/src/arch/gdt_idt.rs`.

The Intel 82540EM (`e1000`) driver uses DMA. The network stack handles Ethernet II, ARP, IPv4, ICMP ping, UDP, DHCPv4, and DNS A-record lookups. It also has a small TCP/HTTP client. See `kernel/src/drivers/e1000.rs` and `kernel/src/net/`.

Limine brings up the additional CPU cores (`kernel/src/arch/smp.rs`). USB boot keyboards and mice work on xHCI root ports, including composite receivers with both boot interfaces. The Intel ICH AC97 driver synthesizes 48 kHz, 16-bit stereo PCM and plays it over DMA, with the PC speaker as a fallback.

The taskbar shows battery percentage when kui recognizes the Dell Latitude 5450 BIOS 1.24.0 battery controller and can read its charge. A `+` after the percentage means the battery is charging. The Latitude 5450 BIOS 1.24.0 profile can also probe its 0488:104B I²C clickpad for pointer movement and physical clicks. It requires verification on the laptop.

## Layout

- `openui-core/` contains the `no_std` OpenUI Lang 1.0 streaming parser, the reactive `$state` evaluator, and the sandboxed `KuiVm` bytecode engine.
- `kernel/` is the x86_64 kernel that Limine boots.
  - `src/arch/` has the GDT, IDT, interrupt stubs, 8259 PIC, 8254 PIT, local APIC timer fallback, and port I/O.
  - `src/drivers/` has COM1 UART, PS/2 keyboard and mouse, PCI enumeration, CMOS RTC, and the PC speaker (`0x42`/`0x43`/`0x61`).
  - `src/mm/` sets up the heap from Limine's memory map and HHDM.
  - `src/gfx/` draws the 1280x720 desktop, including the 8x16 bitmap font, 16x16 and 32x32 icons, and Win95-style window frames.
  - `src/ui/` turns OpenUI Lang nodes into framebuffer widgets.
  - `src/os/` handles windows, the taskbar, Start menu, Run dialog, stream console, and the in-memory `/apps` store.
- `bridge/bridge.py` connects QEMU's COM1 UNIX socket to OpenUI Gateway using the Python standard library.
- `scripts/` fetches the Limine v9 binaries, builds the bootable UEFI/BIOS ISO, and starts QEMU.

## License

kui source is [MIT-licensed](LICENSE). Bundled Papirus artwork uses
[GPL-3.0](assets/icons/papirus/LICENSE). The Inter glyph atlases use
the [SIL Open Font License 1.1](assets/fonts/compact-ui/OFL.txt).
