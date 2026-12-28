# Xbox 360 (Xenon PowerPC64) Kernel Bring-Up

`kui` builds a freestanding, big-endian PowerPC64 kernel for the Xbox 360 (`build/kui-xenon.elf`) that boots through **XeLL (XeLL-Reloaded)** — from a FAT32 USB stick, a burned DVD, or TFTP — and starts an **interactive `kui` desktop** rendered through kui's real `gfx` chrome, `ControlStyle`, OpenUI `render_node` / `KuiVm` runtime, text editing, fonts, and icon pack onto the **Xenos 32x32 tiled scanout**.

Nothing in this path touches `/boot`, Limine, x86 PC drivers, or the x86_64 kernel's boot path. x86_64 and PowerPC64 share `kernel/` and `openui-core` behind architecture gates.

## Compact desktop and boot assets

PowerPC uses the shared charcoal palette, Helvetica text, selection colours and taskbar bevels. At 1280×720 the 30 px taskbar starts at y=690. System opens at (116, 20) with a 592×380 frame, Run at (116, 412) with a 600×172 frame, and OpenUI at (864, 24) with a 400×290 frame. The desktop shortcut pitch is 65 px when every label fits on one line. System reports Xbox hardware and has its own panel layout.

The [media builder](../scripts/xenon_media.py) writes a separate KUIICON1 file named `se98.bin`. XeLL reads it as an initrd using `kboot.conf`. The kernel accepts the reserved physical locations used by XeLL 0.993 and newer libxenon, checks the length, and validates the pack signature before drawing icons. A successful load prints `KUI-SE98-MODULE-PASS`. A direct ELF launch without an initrd uses the existing Classic artwork for the whole session. The native kui mark stays the same.

The USB and DVD images include `artwork.zip` with the [SE98 licence](../assets/icons/se98/LICENSE), original PNGs, [provenance](../assets/icons/se98/origins.tsv), packing script and [Helvetica notice](../assets/fonts/helvetica/COPYING). Keep the archive with the boot files when redistributing them.

### Interactions that work natively on PowerPC

- **Windows:** click to focus/raise, drag by titlebar, resize via grip, minimize/maximize/restore/close caption buttons, taskbar button toggle (click active task button to minimize, click again to restore), `F2` toggles OpenUI monitor, `F5` restarts the desktop shell, `Meta`/`Super` or Start button opens Start menu, arrow keys + `Enter` + `Esc` navigate it.
- **Run prompt:** click the field or use quick buttons (`Synth`, `Plasma`, `Hardware`, `Theme`); type commands (`plasma`, `synth`, `pulse`, `hardware`, `theme`, or raw `Window(...)` OpenUI source) and press `Enter`.
- **Native OpenUI apps:** `plasma.oui`, `synth.oui`, `pulse.oui`, `dashboard.oui`, and `inspector.oui` are embedded from `bridge/examples/` and run through kui's real `StreamingParser`, `Runtime`, `KuiVm`, and `ui::renderer::render_node` — buttons, sliders, toggles, tabs, text fields, Canvas drawing, and live `sys.mem` / `sys.hw` / `sys.info` / `sys.task` host queries execute on PowerPC. `Pulse` VM tasks and VM interval modules run on the timebase/logical clock.
- **Terminal:** in-kernel PowerPC command console (`help`, `version`, `sysinfo`, `mem`, `drivers`, `ls`, `cd`, `pwd`, `cat`, `more`, `open <app>`, `plasma`/`synth`/`pulse`/`hardware`, `theme compact|classic`, `echo`, `uptime`, `events`, `reboot`, `poweroff`, `clear`, Up/Down command history). The inline prompt shows `xenon $ ` without USB storage, `boot:/ $ ` for the read-only volume or `data:/ $ ` for KUI_DATA. Changing directories updates the path. Escape clears the input and cancels a pending change. Terminal never adds `confirm` to command history. Page Up and Page Down move ten rows, and the wheel moves three rows per tick.
- **Event Recorder:** records real window/input/shell events with timestamps; Clear button works.
- **System inspector tabs:** General (live RAM, CPUs, timer, audio, heap graph), Processes (thread model + open windows), Network (link + USB status), Hardware (Xenos mode, addresses, boot path, on-screen control help), Widgets (quick-launch buttons), Clock (timebase clock + UTC offset buttons).
- **Power menu:** Start → Power → *Shut down* / *Restart* confirmation dialogs (or `Y` to confirm, matching the dialog hint) send SMC power-off (`0x82, 0x01`) or SMC warm-reset (`0x82, 0x04, 0x30`) commands to the console's System Management Controller. *Restart desktop* restarts the desktop shell without rebooting hardware.

### Native user mode

Try `say hello | upper` in Terminal. It prints `HELLO`. Run `upper` alone to convert one line of input. In a pipeline it converts ASCII letters until EOF. Double quotes keep spaces and operators in a single argument.

| Program | What it does |
| --- | --- |
| `say text` | Writes the text and a newline. |
| `upper` | Converts lowercase ASCII to uppercase. |
| `copy` | Copies input to output until EOF. |
| `count 100` | Prints the numbers 1 through 100. The limit is 10,000. |
| `show "notes.txt"` | Reads a snapshot from the selected FAT32 volume. |
| `say hello \| save "notes.txt"` | Creates a new file at the root of the selected KUI_DATA disk. |

Select the writable disk with `use data` first. Both file commands run in the foreground and handle up to 64 KiB per file. Only a successful close commits the buffered output through the FAT32 journal. An existing name, a failed producer or cancellation before close leaves the destination untouched.

Start a background job with `copy &`. Use `jobs` to see its number. Replace `N` in `fg N` to bring it to the foreground, `wait N` to see its exit status or `kill N` to cancel the whole pipeline. The shell remembers the last 32 background completions. Ctrl-D sends EOF. Ctrl-C or Escape cancels the foreground job. Closing Terminal releases all jobs. Program input stays out of shell history.

The [build](../scripts/build-xenon.sh) links the [six programs](../userspace/xenon/) as separate executables with a [common linker script](../userspace/xenon/link.ld). The kernel carries their ELF images. On launch, the [loader](../kernel/src/arch/xenon/user/image.rs) validates a static big-endian PPC64 ELFv2 executable, copies its load segments and zeroes the rest. It rejects dynamic linking, shared pages between segments, writable executable pages, and entries outside file-backed code.

Each process owns a 1 MiB address range starting at `0x10000000`, a 64 KiB stack at the top, an unmapped guard page below it and a 256 KiB hashed page table. [Entry and exception handling](../kernel/src/arch/xenon/user/transition.S) switches between the real-mode kernel and translated problem state on CPU 0. Each address space gets a fresh virtual segment ID. Traps save all integer registers on return to the kernel. Floating point and vector instructions are disabled in user mode.

The [dispatcher](../kernel/src/arch/xenon/user/mod.rs) starts with a 16-byte-aligned stack in r1, the address of a NUL-terminated argument in r3, its byte length in r4 and the entry address in r12. Programs use `sc` with the call number in r0 and arguments in r3–r5. The result is in r3. A set CR0.SO indicates a positive errno in r3.

| Call | Arguments and behavior |
| --- | --- |
| 1 exit | Status |
| 3 read | fd 0 or a file descriptor, destination, length. A canonical read waits for a line or EOF. |
| 4 write | fd 1, 2 or a file descriptor, source, length. Each read or write transfers at most 4096 bytes. |
| 5 open | NUL-terminated path (up to 1,024 bytes), flags. Use 0 for read or 0xc1 for exclusive creation. Returns fd 3–10. |
| 6 close | File descriptor. Discards the handle even if committing the file fails. |
| 20 getpid | Returns the process ID. |
| 54 ioctl | fd 0–2, `0x40087468`, destination for four big-endian u16 values giving rows, columns, pixel width and pixel height. |

The [scheduler](../kernel/src/arch/xenon/user/scheduler.rs) rotates between runnable jobs and their pipeline stages on CPU 0. Up to six processes can run at once. Each stage yields on a system call, timer tick, exit or fault. The [shell](../kernel/src/arch/xenon/shell/jobs.rs) handles up to eight dispatches per poll. It shares [PTYs](../kernel/src/pty.rs), [pipes](../kernel/src/pipe.rs) and [stream I/O](../userspace/stream.h) with x86. Process launch, wait and cancellation are shell operations. There is no fork or Linux ABI on Xenon.

**Trust boundary.** Only bundled programs can run. The Xenon interpreter used in the lab allows a text-page store and a privileged MSR read. Direct ELF boot also leaves the timebase stopped. XeLL enables the timer. QEMU enforces the tested page and instruction restrictions. Physical console behavior has not been verified. Do not treat this as a sandbox for external binaries.

### What does not run natively on PowerPC

- **x86-64 Linux ELF userland binaries** (`busybox`, the graphical Files client, X11/Emacs userland, `linux-demo.elf`) cannot execute natively on a PowerPC CPU. Those desktop icons/menu entries exist to preserve 1:1 desktop parity, and open an honest native information window when clicked. Native OpenUI apps and the PowerPC terminal do not depend on them.
- **x86 PC hardware drivers** (PCIe xHCI on PC, PS/2, SATA/AHCI PC, Wi-Fi 8260, AC'97/HDA) are gated to `x86_64`. PowerPC uses its own Xenon-specific modules under `kernel/src/arch/xenon/`.

## Hardware support on PowerPC64 Xenon

- **Boot & ELF handoff (`entry.S`, `linker-xenon.ld`):**
  - XeLL-compatible big-endian ELF32 (`ET_EXEC`, `EM_PPC`, entry `0x01200000`), containing 64-bit PowerPC instructions; `llvm-objcopy -O elf32-powerpc` converts the ELF64 image into the ELF32 container XeLL requires.
  - Branch at `_start` skips XeLL's `ARGV_MAGIC` (`entry+4`) and `argv` (`entry+8`) header; secondary threads starting at `entry+0x60` park in a low-priority loop, and any extra threads entering at `_start` are parked by `PIR != 0` (verified by clean UART output on Xenon's direct ELF loader).
  - Sets `MSR` explicitly: 64-bit `SF=1`, `FP=1`, `VEC=1` (AltiVec native on Xenon PPE, 16-byte-aligned stack), and clears `EE`, `ME`, `SE`, `BE`, `IR`, `DR` — no MMU translation or stray PC IRQs.
  - Zeroes `.bss` (excluding its own stack above `__bss_end`) and sets `r12` for PowerPC64 ELFv2 TOC setup before calling `xenon_main`.
- **Heap (`mm.rs`):** `linked_list_allocator::LockedHeap` initialized **before any `String`/`Vec` allocation**, above `__heap_start`, capped at 32 MiB and strictly below both the XeLL FDT and the Xenos framebuffer floor (`0x1E000000`).
- **FDT (`fdt.rs`):** zero-allocation FDT v17 parser for `/model`, `/memory/reg` (`#address-cells`/`#size-cells`), `/cpus` count and `timebase-frequency`, and `/chosen/bootargs` (supports `chrome=classic` to boot in Classic chrome).
- **Timing (`timebase.rs`):** hardware-independent CPU-cycle countdown delays plus `mftb` detection. On hosts whose timebase advances (real Xbox 360 hardware, QEMU) frame pacing uses `mftb`; on emulator hosts with a frozen timebase it falls back to a monotonic logical clock so animations, caret blink, clocks, and VM tasks still advance.
- **Display (`xenos.rs`):**
  - With translation disabled, reads the Xenos plane address, pitch in pixels and visible dimensions through the real-mode PCI window at `0x80000200EC800000`. If the plane dimensions are invalid, kui checks the scaler viewport. It leaves XeLL's display timing alone.
  - Packs `0x00RRGGBB` into Xenos's exact 32x32 macro-tiled BGRA layout (matching libxenon's `console_pset32`), rounds stride to 32-pixel macro-tiles (`stride_h` also tile-aligned, e.g. 1280x736 for 1280x720), and flushes changed 4 KiB tiles through 128-byte `dcbst` lines followed by `sync`. Between desktop frames the driver restores the old cursor from the saved scene and writes the new cursor directly to Xenos. Only the tiles touched by those two footprints need flushing.
  - Unreadable registers default to 640x480 at `0x1E000000`. For a console known to boot XeLL at 1280x720, `KUI_XENON_FALLBACK=720p make xenon` selects that size only if detection fails after a XeLL handoff. Direct ELF boots retain the 640x480 default. The boot log identifies the chosen source and pitch.
- **USB 2.0 EHCI at boot (`ehci.rs`, `ehci_hw.rs`):** claims high-speed root ports on Xenon's southbridge EHCI functions (`0x1414:0x5805` at PCI `0xD0121000`, `0x1414:0x5807` at `0xD0129000`, using XeLL's initialized BARs). Low/full-speed devices and empty ports stay on the OHCI companions for hot-plug input. Bulk transfers use hardware-maintained data toggle (`QH_TOGGLE_CTL = 0`) initialized from a per-endpoint-address toggle table, clear endpoint halts on `HALT` (`CLEAR_FEATURE(ENDPOINT_HALT)` resetting both device and host toggle to `DATA0`), and give short bulk IN requests a full max-packet-sized DMA window so devices returning CSW data directly cannot overflow. F1 lists high-speed root devices, USB IDs, revisions and interface endpoints. Plug high-speed devices in before starting XeLL.
- **USB storage** ([transport](../kernel/src/arch/xenon/usb_disk.rs), [FAT32](../kernel/src/arch/xenon/fat32.rs), [Terminal commands](../kernel/src/arch/xenon/usb_browser.rs)). At boot kui keeps the first compatible high-speed USB disk with SCSI transparent bulk-only transport and 512-byte sectors. It reads sectors on demand using `READ(10)`. The desktop shares one EHCI queue per controller and retains separate device data toggles. The boot volume and ordinary disks stay read-only.
  - Plug the disk in before boot and choose **Start → Terminal**. Use `ls` to list the root, `cat kboot.conf` to read the boot configuration, `cd Folder name` to enter a folder and `cd ..` to return. `cd /` goes to the root and `pwd` shows the current path. `drivers` lists drivers.
  - Paths may be absolute or relative. Spaces work with or without double quotes. The reader accepts long names and short aliases, with case-insensitive ASCII matching. Aliases appear in brackets. Use the wheel for scrollback and `more` for output beyond 100 rows.
  - The volume can start at sector zero or in the first primary MBR FAT32 partition (type 0x0B or 0x0C). The reader validates partition and cluster bounds, rejects cycles, and limits each command to 512 sectors after mounting. `cat` accepts UTF-8 text files up to 64 KiB. Unsupported layouts, oversized reads and I/O failures produce Terminal errors. No GPT, hotplug, or drive switching yet.
  - Older generated USB images may declare twice the size of their MBR partition. Use a newly packaged image or copy the four boot files to an existing correctly formatted FAT32 volume. Back up any data before replacing an image.
  - **Writable files** require the packaged 192 MiB USB image. Flash only a spare stick. Reflashing erases both partitions. Copying the boot files by hand leaves the disk read-only. The Terminal starts on the boot volume. Try the following sequence on a fresh image.

    ```text
    use data
    create empty.txt
    write note.txt Hello from Xenon
    rename note.txt "My note.txt"
    cat My note.txt
    write "My note.txt" Replacement text
    confirm
    rm empty.txt
    confirm
    ls
    use boot
    ```

    `write` creates or replaces a whole file with the rest of the line. The Terminal accepts 200 characters per command. Quote filenames containing spaces. Replacement and deletion show the full name and size before asking for `confirm`. Use `cancel`, Escape or another command to abandon the request. Creation and renaming reject name collisions, including short aliases. Deletion frees clusters without erasing their contents.

    The [writer](../kernel/src/arch/xenon/fat32/write.rs) supports ordinary files in the root of KUI_DATA. The limits are 64 KiB per file, 80 printable ASCII characters per name subject to FAT restrictions, and 255 directory slots shared by names and aliases. The Xbox port only has uptime, so new and replaced files use the FAT epoch (1980-01-01) for unknown modification dates. Keep this volume dedicated to kui. Subfolders, protected files, oversized files, dirty or inconsistent metadata and changes exceeding the 40-sector journal can block writes. There is no hotplug support.

    The [image builder](../scripts/xenon_data.py) fixes the partition boundaries and reserves space for a volume marker and redo log. kui checks the geometry, both boot records and the marker. Before editing, it checks all live chains, both copies of each FAT sector used and the fixed root allocation. New contents go into unused clusters. The driver flushes and reads back data and journal pages before publishing the checksummed commit record. It then applies and verifies the metadata before clearing the record. Writes require a drive that honors SCSI cache flushes and whole-sector writes.

    After a failed write, restart with the same stick and run `use data` before opening it on another OS. This replays any committed transaction. Check the file before retrying. If recovery reports damage, stop and preserve an image of the stick. Torn sectors, faulty flash and drives that acknowledge writes prematurely can still lose data.

    Run `cargo test --locked -p openui-core --test xenon_fat32` for failure injection. Run `cargo test --locked -p openui-core --test xenon_ehci fat32_usb -- --ignored --nocapture` for disposable QEMU USB disks with dosfstools and mtools.

- **Internal Wi-Fi radio (`wifi.rs`):** the Marvell 88W8786U USB module (`045e:0765`, separate from the wireless pad receiver) runs firmware from its own onboard SPI flash; no host firmware file is needed. Boot sequence:
  1. Safe state probe with a framed `FUNC_INIT` (`0x00A9`) command on endpoint 1 (`0x01` OUT / `0x81` IN).
  2. Only when it identifies as **boot ROM** (8-byte reply with type word `1`), send the 16-byte `MRVL` message to start flash firmware and wait for `EVENT_INIT_DONE` (`0x07`). Already-running firmware (a `TYPE_CMD`/`TYPE_EVENT` frame) is never sent `MRVL`.
  3. Runtime `FUNC_INIT`, then read-only `GET_HW_SPEC` (`0x0003`) reporting firmware release and permanent MAC.
  4. Legacy wildcard scan (`0x0006`, `bss_mode` ANY, zero BSSID filter, `NUMPROBES`/`CHANLIST` TLVs) in 4-channel batches across channels 1–11, parsing SSID, channel, RSSI and security (open / enc / WPA2 RSN), deduplicated by BSSID. Power-save enable and `SET_BSS_MODE` are not sent because this firmware rejects them.
  F1 shows the bring-up log and scanned networks; System inspector → Network also shows a `Wi-Fi` summary row.
- **Wi-Fi networking (`wifi_net.rs`, `wpa2.rs`, `crypto.rs`, `net.rs`, `http.rs`):** after boot Wi-Fi bring-up, `ehci_hw` re-opens the live EHCI controller without resetting ports and runs a non-blocking network manager once per desktop tick. All firmware command responses are tracked with deadlines rather than blocking waits, and idle USB IN pipes are polled every 15 ms so cursor/input stay responsive.
  - **Association and encryption:** infrastructure association (`HostCmd_CMD_802_11_ASSOCIATE`) for **Open** and **WPA2-CCMP-PSK** networks (SSID, BSSID, channel, beacon period, rates, auth and RSN TLVs built from scan results). WPA2 runs the four-way EAPOL-Key handshake in software on data endpoint 2 (PBKDF2-HMAC-SHA1 PMK, PRF-SHA1 PTK, HMAC-SHA1 MIC verify/generate, RFC 3394 AES key unwrap of GTK, AES-128 primitives implemented in clean-room Rust and checked against FIPS/RFC/Python/OpenSSL vectors). **M4 is transmitted on endpoint 2 before pairwise (`PTK`) and group (`GTK`) keys are installed** via `HostCmd_CMD_802_11_KEY_MATERIAL` using V1 or V2 format selected by the `KEY_API_REV` TLV from `GET_HW_SPEC`. Firmware events (link sensed, deauthenticated, disassociated, link lost) are handled on endpoint 1. M1/M3 retransmissions and MIC failures are handled cleanly; wrong passwords time out without wedging the radio.
  - **IPv4 stack (`net.rs`):** ARP (request/reply, cache, packet queueing while resolving), DHCP client (DISCOVER/OFFER/REQUEST/ACK, NAK and timeout reporting, T1/T2 lease timers), ICMP echo (ping and reply), UDP sockets with checksums, DNS A-record resolver (with compressed-name pointer bounds checks), and a TCP client (SYN/SYN-ACK, sliding window, partial-ACK trimming, RTT estimation, RTO backoff and 3-duplicate-ACK fast retransmit, RST and clean FIN close).
  - **Live OpenUI over Wi-Fi (`http.rs`):** non-blocking HTTP GET (`http://host[:port]/path` or IPv4 literal) supporting `Content-Length`, `Transfer-Encoding: chunked` and EOF-delimited bodies within bounded memory. When the reply completes, its OpenUI source is loaded directly into kui's native OpenUI window (`StreamingParser` + `KuiVm`), generating a live interface from a server on your Wi-Fi network.
  - **Wi-Fi window UI and controls:** open **Wi-Fi** from **Run → `wifi`**, **Terminal → `wifi`**, or **System → Network → `Wi-Fi networks...`**. Buttons: `Rescan`, `Connect`, `Disconnect`, `Ping gateway` (an automatic gateway ping also runs right after DHCP bind). Click a network row or use **Up/Down** to select, **Enter** to focus password (WPA2) or connect (open). The **SSID** field can be edited (including for `<hidden>` networks); the **Pass** field is masked as `*` and **Tab** moves between fields. **Enter** in the password field connects. The **URL** field plus **Fetch** downloads OpenUI over `http://` and opens it in a native OpenUI window.
  - **Secret hygiene and limits:** passphrases are typed on the Xbox console with the USB keyboard and are never written to source, git, the USB stick, UART or F1/Event Recorder logs. Passphrases are only borrowed during PMK derivation and dropped immediately; `WPA2` password field is cleared after a successful connect request. Firmware and driver debug lines never print key material. **Supported now:** Open and WPA2-CCMP-PSK 2.4 GHz networks, IPv4, HTTP (`http://`) for OpenUI fetches. **Not implemented in this milestone:** WPA3-SAE, WPA/TKIP-only or enterprise 802.1X networks, HTTPS/TLS (`https://` URLs are rejected with an explanatory message), IPv6, Wi-Fi Direct, and USB mass-storage writes.
- **USB input (`ohci.rs`, `usb_desc.rs`, `usb_hid.rs`):**
  - Clean original polling **USB OHCI 1.0a** stack for the two southbridge OHCI controllers, discovered via PCI config space (`0xD0120000` bus 1 dev 4 fn 0, `0xD0128000` bus 1 dev 5 fn 0) with BAR0 assignment into the secondary-bus MMIO window (`0xEA002000` / `0xEA004000`) when firmware did not assign it, PCI memory-space/bus-master enable, and legacy INTx disabled.
  - Big-endian PowerPC descriptor words are stored little-endian (`to_le()` / `u32::from_le()`); CSRs use matching little-endian conversion verified against Xenon emulator's PCI bridge. Every ED, TD, HCCA, and data buffer occupies whole 128-byte cache lines; cache flushes (`dcbst`) and invalidations (`dcbf`) never touch neighboring descriptors.
  - **Bounded timeouts everywhere** (hard iteration budgets plus timebase checks where available) and detection of non-DMA register stubs: boot and desktop never hang on missing hardware or emulator register stubs.
  - USB chapter-9 enumeration (`GET_DESCRIPTOR`, `SET_ADDRESS`, `SET_CONFIGURATION`, best-effort HID `SET_PROTOCOL` and `SET_IDLE`), hot-plug detection and `STALL` recovery. Idle input endpoints stay armed between reports.
  - Devices supported:
    - **USB HID boot keyboards** (US layout, Shift, CapsLock, Ctrl+A select-all, Shift+arrows selection, arrows/Home/End/PgUp/PgDn/Delete, F1/F2/F3/F5, GUI key → Start menu, key-down edge tracking so held keys don't repeat-storm).
    - **USB HID boot mice** use report mode when the descriptor specifies a button byte and signed 8-bit relative X, Y and wheel deltas without a report ID. Other layouts keep boot mode. Each wheel tick scrolls three rows under the pointer in Terminal, Event Recorder, the OpenUI monitor and overflowing Start menus. F1 captures the wheel for the boot log. Scrolling leaves keyboard focus in place. Running a command returns Terminal to the newest line.
    - **Wired Xbox 360 controllers** (`0x045E:0x028E`, PDP `0x1BAD:0xF900`, or interface subclass `0x5D`; Play & Charge `0x028F` excluded).
    - **Wireless Xbox 360 controllers** via Microsoft receivers (`0x045E:0x0291`, `0x02A9`, `0x02AA`, `0x0719`). Each of the four controller slots gets one startup query. The System footer counts USB hosts, receivers, pads, keyboards and mice. A wireless pad counts once kui receives its first input report.
  - Controller-to-desktop mapping:
    - Left stick = mouse cursor. Light tilt gives fine control and full tilt targets 1,600 pixels per second. The input loop targets a 4 ms poll interval between paints.
    - `A` = left click, `X` = right click, `B` or `Back` = `Esc`, `Y` = Run dialog
    - D-pad = arrow keys, `Start` = Start menu
- **Sound (`sound.rs`):** non-blocking square-wave synthesizer on Xbox 360's 48 kHz s16 stereo audio DMA ring (`0xEA001600`, 64 KiB PCM ring and 32 descriptors placed in `.bss` below the 32 MiB audio DMA limit). Plays `Synth` piano keys, `audio.play` syscalls, and `Play Chord` (3-voice triad) with four voice mixing, and never blocks the UI waiting for ring space. Speaker mute toggle in the taskbar tray works.
- **SMC UART (`uart.rs`):** bounded-timeout serial logging at `0xEA001014`/`0xEA001018` with `eieio`/`sync` barriers and full per-character budget so real 115200-baud timing never drops characters; cleanly disabled when UART status is absent (e.g. QEMU `-machine mac99`).
- **Diagnostics & verification signals:** prints stage markers on SMC UART (`KUI-XELL-HANDOFF-PASS`, `KUI-XENOS-FB-PASS`, `KUI-DESKTOP-PASS`, `KUI-TEST-PASS`) after verifying scanout readback and the taskbar landmark pixel. On QEMU `-machine mac99` it runs six shared desktop checkpoints and one native Terminal checkpoint and writes RGB24 frames + `PASS` mailbox status for external verification.

## Build

Requires `clang`, `ld.lld`, `llvm-objcopy`, `cargo`, `rust-src` (for `-Zbuild-std`), `xorriso`, and `dosfstools` + `mtools` for packaging:

```sh
make xenon           # builds build/kui-xenon.elf (ELF32 BE PPC, entry 0x01200000), zero warnings
make xenon-package   # writes USB and DVD images and their boot files to build/xenon-dist/
```

## Verification

```sh
make check-xenon       # fast cross-architecture pixel test on QEMU PowerPC 970 + host reference
cargo test --locked -p openui-core --test xenon_crypto --test xenon_wpa2   # WPA2 crypto KATs and 4-way handshake state machine
cargo test --locked -p openui-core --test xenon_net --test xenon_wifi_net # ARP/DHCP/ICMP/DNS/TCP/HTTP + full Wi-Fi manager simulation
cargo test --locked -p openui-core --test xenon_wifi_ui --test xenon_wifi  # Wi-Fi window UI + Marvell wire framing
cargo test --locked -p openui-core --test xenon_fat32
cargo test --locked -p openui-core --test xenon_ehci browse_fat32_usb -- --ignored  # disposable QEMU disk, mkfs.fat and mtools
cargo test --locked -p openui-core --test xenon_ehci -- --include-ignored  # QEMU EHCI + usb-storage + usb-redir radio (both boot ROM and running) + OHCI keyboard
make check-xenon-all   # QEMU PowerPC + Xenon direct ELF + XeLL-Reloaded 0.993 in Xenon (full suite)
make check             # runs all workspace unit tests including openui-core/tests/xenon.rs
```

The [guest checks](../kernel/src/arch/xenon/user/check.rs) interleave processes at identical virtual addresses, verify separate PTYs, fault on kernel and guard-page reads, and check bad syscall buffers, EOF, Ctrl-C and window size. QEMU also checks code writes, execution on the stack, privileged instructions and repeated preemption. Direct ELF runs the checks automatically. The XeLL test disc adds `usertest` to the kernel command line and checks preemption. Packaged media omit this argument. The [job tests](../kernel/src/arch/xenon/user/check/jobs.rs) exercise a 10,000-line pipeline alongside a blocked job, cancellation and file operations on a disposable FAT32 image. Run host tests with `cargo test --locked -p openui-core --test xenon_user --test xenon_files --test xenon_pipeline`.

With the local Xenon/XeLL lab (`~/kui-artifacts/xell-lab`), `python3 scripts/check-xenon.py --mode all` verifies:

1. **QEMU PowerPC 970 (`-machine mac99`, direct ELF entry with a blank ROM and a working decrementer)** runs the shared `shell::reference_script`:
   - Checkpoint 0: default desktop settle.
   - Checkpoint 1: Start menu opened via a simulated mouse click on the Start button (asserts menu open).
   - Checkpoint 2: menu closed via `Escape`, then Plasma launched by a simulated mouse click on the Run dialog's Plasma quick button (asserts OpenUI Plasma window exists) plus animation ticks.
   - Checkpoint 3: Terminal opened and `help` + `Enter` typed via key events (asserts help output executed).
   - Checkpoints 4 and 5 show 60 lines of Terminal history before and after one wheel-up tick with a stationary pointer. The first visible line moves from 40 to 37.
   - The additional PowerPC checkpoint checks Terminal input, pipeline output and the `jobs`, `fg`, `wait` and `kill` commands. The capture is `build/xenon/native-terminal.png`.

   All six shared 1280x720 RGB24 frames are dumped from guest RAM via QMP and compared **byte-for-byte** against a native x86_64 host build of the same `shell.rs`/`gfx`/`ui` code ([scripts/xenon-host-ref.rs](../scripts/xenon-host-ref.rs)). Expected: `0` differing bytes on all six.
2. **Xenon direct ELF boot** in the Xbox 360 emulator: FDT/heap/timebase/UART/USB init, live OpenUI runtime, scanout readback + taskbar landmark checks, and Xenos physical scanout dump (untiled BGRA → PNG, asserting rich color diversity and the Compact taskbar rule color).
3. **XeLL-Reloaded 0.993 → `dvd0:/xenon.elf`** in Xenon: official XeLL second stage boots, mounts virtual optical media, loads the separate icon pack and ELF, hands off the FDT, and kui's interactive desktop runs onto Xenos scanout (`KUI-XELL-HANDOFF-PASS` through `KUI-TEST-PASS` + Xenos scanout PNG capture).

Unit tests in [openui-core/tests/xenon.rs](../openui-core/tests/xenon.rs) cover FDT parsing/rejection, Xenos tiling bijection and BGRA packing, display register validation, USB setup packets, USB device/config descriptor walking (including `bLength = 0` guards), keyboard shift/caps/Ctrl+A/selection/edge rules, mouse and wired/wireless controller report decoding, OHCI register constants, and sound voice mixing/expiry.

## Running on a physical Xbox 360

You need a console that already boots **XeLL** (e.g. XeLL-Reloaded on a JTAG/RGH console). Nothing is flashed to NAND by this project.

1. Run `make xenon-package` (or download the PR's preview assets).
2. Choose a medium:
   - **FAT32 USB stick**. Copy `xenon.elf`, `kboot.conf`, `se98.bin` and `artwork.zip` to the root of the first FAT32 partition. The supplied USB entry uses `uda0:/`. If XeLL lists another device, change both prefixes in the configuration. The DVD entry uses `dvd0:/`.
   - **Flash-ready USB image:** write `kui-xenon-usb.img` to a USB stick with balenaEtcher / Rufus (DD image) / `dd` (erases the stick). It has a standard MBR, a FAT32 LBA (`0x0C`) partition at LBA 2048, and all four files in the root directory. A second 64 MiB FAT32 partition holds KUI_DATA. Plug into Xbox 360 and boot XeLL.
   - **DVD:** burn `kui-xenon.iso` as an image to DVD-R and boot XeLL — XeLL loads `dvd0:/xenon.elf` automatically (this exact DVD path is tested end-to-end in Xenon).
   - **TFTP / network:** serve `xenon.elf` as XeLL's boot file over TFTP (XeLL fetches `xenon.elf` over TFTP by default).
3. Display & controls:
   - On HDMI or component-HD cables, XeLL typically selects **1280x720**, giving the exact ISO desktop geometry. On VGA it selects **1024x768**, and on composite/SD **640x480** (windows clamp via `fit_rect` just like `KuiOs`). The driver never changes XeLL's negotiated display mode — it draws directly into XeLL's active Xenos framebuffer.
   - Plug a USB keyboard/mouse and/or connect a wired Xbox 360 controller (or power on a wireless controller paired with the console's internal receiver). Input is polled immediately once the desktop appears.
   - SMC UART logs (`115200` or SMC debug UART) print `kui 0.5.0 PowerPC64 BE kernel` and `KUI-DESKTOP-PASS` on successful desktop start.
   - If hardware ever needs a reset, power-cycle the console normally; nothing persistent is modified.

## Source layout

- [kernel/src/main.rs](../kernel/src/main.rs) — architecture gates plus minimal pure `drivers::{ps2, pcspeaker}` platform glue on PowerPC.
- [kernel/src/arch/mod.rs](../kernel/src/arch/mod.rs) — exports `arch::xenon` on `powerpc64`.
- [kernel/src/gfx/framebuffer.rs](../kernel/src/gfx/framebuffer.rs) — scanout hooks gated to `x86_64` so shared `Framebuffer` rendering is target-clean.
- [kernel/src/ui/mod.rs](../kernel/src/ui/mod.rs), [kernel/src/ui/renderer.rs](../kernel/src/ui/renderer.rs), [kernel/src/ui/native_controls.rs](../kernel/src/ui/native_controls.rs) — shared OpenUI node renderer and extracted `NativeControls` (x86-only items gated so `ui/` compiles cleanly on both architectures without touching x86 behavior).
- [kernel/src/arch/xenon/entry.S](../kernel/src/arch/xenon/entry.S), [kernel/linker-xenon.ld](../kernel/linker-xenon.ld) — entry/handoff/MSR setup and ELF layout.
- [kernel/src/arch/xenon/mod.rs](../kernel/src/arch/xenon/mod.rs) — boot orchestration, QEMU reference mailbox runner, live interactive desktop loop, and SMC power actions.
- [kernel/src/arch/xenon/shell.rs](../kernel/src/arch/xenon/shell.rs) — console services, System tabs, Terminal, Event Recorder, OpenUI app host and deterministic reference script. The [shared desktop](../README.md#where-to-change-shared-behavior) owns window policy, Start, Run and the taskbar.
- [kernel/src/arch/xenon/xenos.rs](../kernel/src/arch/xenon/xenos.rs), [mm.rs](../kernel/src/arch/xenon/mm.rs), [fdt.rs](../kernel/src/arch/xenon/fdt.rs), [timebase.rs](../kernel/src/arch/xenon/timebase.rs), [uart.rs](../kernel/src/arch/xenon/uart.rs) — platform primitives.
- [kernel/src/arch/xenon/ohci.rs](../kernel/src/arch/xenon/ohci.rs), [ehci.rs](../kernel/src/arch/xenon/ehci.rs), [ehci_hw.rs](../kernel/src/arch/xenon/ehci_hw.rs), [usb_desc.rs](../kernel/src/arch/xenon/usb_desc.rs), [usb_hid.rs](../kernel/src/arch/xenon/usb_hid.rs), [usb_disk.rs](../kernel/src/arch/xenon/usb_disk.rs), [wifi.rs](../kernel/src/arch/xenon/wifi.rs), [wifi_net.rs](../kernel/src/arch/xenon/wifi_net.rs), [wpa2.rs](../kernel/src/arch/xenon/wpa2.rs), [crypto.rs](../kernel/src/arch/xenon/crypto.rs), [net.rs](../kernel/src/arch/xenon/net.rs), [http.rs](../kernel/src/arch/xenon/http.rs), [sound.rs](../kernel/src/arch/xenon/sound.rs) — USB OHCI and EHCI stacks, HID/Xbox controller decoders, USB disk access with isolated FAT32 writes, Marvell 88W8786U Wi-Fi bring-up, WPA2 association and IPv4/TCP/HTTP networking, and non-blocking audio synthesizer.
- [scripts/build-xenon.sh](../scripts/build-xenon.sh), [scripts/check-xenon.py](../scripts/check-xenon.py), [scripts/package-xenon.py](../scripts/package-xenon.py) — build, verification, and USB/DVD packaging.
