# Changelog

Notable changes to kui follow [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.5.0] - 2026-12-28

kui now boots on both x86-64 PCs and Xbox 360 consoles with XeLL. The PC ISO and the experimental Xbox 360 archive are [separate downloads](https://github.com/zeyadhost/kui/releases/tag/v0.5.0).

### Added

- On PC, choose **Start → GNU Emacs** to open GNU Emacs 30.1 in kui’s X11 server. The Terminal commands `emacs` and `mg` still start OpenBSD mg. ([#89](https://github.com/zeyadhost/kui/pull/89))
- On Xbox 360, boot from USB or DVD through XeLL. Use a controller, keyboard or mouse to open Terminal, Run and the built-in OpenUI apps. Terminal can browse FAT32 volumes and create, rename or delete files on the dedicated `KUI_DATA` partition. The boot volume stays read-only. ([#92](https://github.com/zeyadhost/kui/pull/92))
- Xenon runs six bundled PowerPC programs in private address spaces. Try `say hello | upper`, or start `copy &` and use `jobs`, `fg`, `wait` and `kill`. The new `save` command creates files up to 64 KiB and refuses to overwrite existing names. ([#98](https://github.com/zeyadhost/kui/pull/98))

### Changed

- Compact uses charcoal frames, teal focus and selection, bitmap Helvetica and SE98 icons. Classic remains available. ([#93](https://github.com/zeyadhost/kui/pull/93))
- The graphical file manager on PC adds Places, navigation history, editable breadcrumbs, filtering, sortable columns, an icon view and a preview pane. It asks before replacing or deleting files. Copy works across volumes. Move stays on one volume. ([#94](https://github.com/zeyadhost/kui/pull/94))
- Applications can read mouse wheel movement through the window input API. ([#90](https://github.com/zeyadhost/kui/pull/90))
- Both desktops share window management, input, the OpenUI scheduler and the FAT32 reader. `make all-targets` builds PC and Xbox 360 media from one checkout. ([#96](https://github.com/zeyadhost/kui/pull/96))
- Terminal has a draggable scrollbar and a shared screen model. Compact uses native 8×16 Terminus glyphs. On PC, resizing a running editor updates its grid, and quitting restores the shell output. ([#97](https://github.com/zeyadhost/kui/pull/97))

### Upgrade notes

Back up persistent home images before upgrading. The [Xbox 360 guide](docs/xbox360.md) covers the new boot files and storage layout. Writing the USB image erases the entire target drive, including any existing `KUI_DATA` partition. This version has been tested in the Xenon emulator. Verification on a physical console is still pending.

## [0.4.0] - 2026-12-20

Type `/pulse` in Run to watch kui schedule a task in its bytecode VM. Approve the module and task, then switch from 2 Hz to 10 Hz. The window shows how many calls have run and how many timer ticks elapsed between them. Pause the task and the counter holds still. You can try this offline on the standard ISO. (`53fb561`, [#66](https://github.com/zeyadhost/kui/pull/66))

### Added

- Type `wat` after a failed Terminal command. For a missing directory under `/home` or `/tmp`, Wat can show the exact path, ask for approval, create the folder and retry the command once. Paths and raw output stay local. Without a configured model, Wat labels the sample explanation. (`7cc26c3`, [#73](https://github.com/zeyadhost/kui/pull/73))
- Run CPython 3.11.18 with `python3`. Scripts can work with files, launch subprocesses, use threads and serve HTTP over IPv4. The compressed standard library omits some modules, including `ssl` and `sqlite3`. There’s no pip. (`c9b711f`, [#84](https://github.com/zeyadhost/kui/pull/84))
- Edit files in Terminal with `mg` or `emacs`. Both start OpenBSD mg 7.3, which supports multiple buffers, incremental search and Emacs key bindings. (`2ed6c4d`, [#78](https://github.com/zeyadhost/kui/pull/78))
- Page through a file with `more`, limit a command’s runtime with `timeout` and read kernel counters with `df`, `free` and `uptime`. The expanded BusyBox set includes `du`, `mktemp`, `realpath` and `seq`. (`809629b`, [#79](https://github.com/zeyadhost/kui/pull/79))
- Start Dropbear 2026.95 to open an SSH shell or copy files with SCP. It accepts public keys only and stays off at boot. (`358d67d`, [#83](https://github.com/zeyadhost/kui/pull/83))
- Run `openui3d` to orbit a desk fan, pull its parts apart and inspect a heat pump. The guest renders these scenes on the CPU. (`ac2ee15`, [#86](https://github.com/zeyadhost/kui/pull/86))
- Choose **Start → Apps → DOOM shareware** or run `doom` to play Episode 1. The native port supports keyboard and mouse input and stereo sound effects on supported HD Audio devices. (`d01e125`, [#87](https://github.com/zeyadhost/kui/pull/87))
- On the host, [OpenUI mode for GNU Emacs](openui-emacs/README.md) highlights and indents `.oui` files. It calls the repository tools for validation, terminal rendering and PNG previews. (`31967e2`, [#81](https://github.com/zeyadhost/kui/pull/81))
- The Lua host has two more samples. Advance Pomodoro in five-minute steps or use Time ledger to keep or discard blocks of work. (`ce49a53`, [#75](https://github.com/zeyadhost/kui/pull/75))
- Open **Start → Apps → Reddit search** or type `/reddit` in Run. Each search checks Monid's $0.001880 quote before sending one paid request. Browse up to 25 posts without another call. (`2bc8d67`, [#65](https://github.com/zeyadhost/kui/pull/65))
- In Run, `/weather` picks the driest day in a seven-day forecast within your rain and temperature limits. Type a compiler diagnostic into `/help` to search Stack Overflow, then choose whether to pay for answers. In `/issues`, shortlist public GitHub issues and pull requests and approve a save to `/home/worklist.md`. ([`944b0c7`](https://github.com/zeyadhost/kui/commit/944b0c7de4934e25a0ea127a75a8f50d43e3387d), [#69](https://github.com/zeyadhost/kui/pull/69))
- The three new tools share a $0.01 Monid budget per boot with Reddit search and Terminal. They check the fixed price before each purchase and let you browse cached results for free. Offline examples carry a **Sample** label. In QEMU/KVM, all three windows displayed live results from Monid. The four charges matched the quotes and totalled $0.001400. ([#69](https://github.com/zeyadhost/kui/pull/69))
- Use `/keys` in Run to save, replace or forget a Monid or Nebius Token Factory key. The masked dialog opens with an empty field. The root-only files need a persistent `/home` and are unencrypted on disk. (`94d5a7f`, [#62](https://github.com/zeyadhost/kui/pull/62))
- In an unpaired guest with a saved Nebius key, Run sends prompts directly to `deepseek-ai/DeepSeek-V4.1-Flash-1017`. The host bridge also accepts a separate Nebius profile for the global or US North endpoint. (`94d5a7f`, [#62](https://github.com/zeyadhost/kui/pull/62), `a7513ff`, [#64](https://github.com/zeyadhost/kui/pull/64))
- Press **F3** and run `print 192.0.2.40 a4` with your printer's IPv4 address and paper size. The guest checks the printer's capabilities and sends one 600 dpi practice receipt with an eight-character code over IPP. QEMU tests cover Letter, A4 and A5. A physical HP LaserJet M15w print from the Latitude 5450 over Wi-Fi remains unverified. (`53c7e84`, [#67](https://github.com/zeyadhost/kui/pull/67))
- `make desktop-usb` builds a UEFI stick image for the Intel 8260 desktop with a tagged 4 MiB home partition. QEMU/KVM fixtures cover boot and Gateway pairing. They also check that the key fingerprint survives a reboot. We haven’t verified boot or pairing from this image on the Latitude 5450. (`1359489`, [#59](https://github.com/zeyadhost/kui/pull/59))
- **Start → Wi-Fi** shows signal strength and security. QEMU/KVM fixtures use a simulated 8260 to scan, join a WPA2 network and check IPv4 and DNS details. The v0.4.0 desktop join, pairing and a complete Gateway reply on the Latitude 5450 remain unverified. (`f8b444e`, [#60](https://github.com/zeyadhost/kui/pull/60))
- A dedicated GPT partition on a 512-byte-sector NVMe drive can hold `/home`. kui checks both partition tables, rejects ambiguous or overlapping layouts and rechecks the volume marker and bounds before each write batch. Whole-drive homes still work. (`1e6a46d`, [#61](https://github.com/zeyadhost/kui/pull/61))

### Changed

- Wat’s notebook adopts the v0.1.7 wording and uses Shantell Sans for prose, Geist Mono for commands and Marks for symbols. The duck hops once after a successful fix. Terminal selection, find, context menus and session restore remain outside the port. (`f140979`, [#88](https://github.com/zeyadhost/kui/pull/88))
- The Intel 8260 checks board and firmware limits before joining a 20 MHz channel. A fresh scan must find the exact access point you chose. If the first DHCP discovery times out after a confirmed send, the retry requests a unicast reply. (`e2cf7e7`, [#71](https://github.com/zeyadhost/kui/pull/71))
- Browse up to 64 access points and see why a WPA3-only network is unavailable. After a clean disconnect, press **R** to rescan and enter the passphrase again. The old sockets and lease are retired. A failed shutdown still requires a restart. (`493f6ba`, [#72](https://github.com/zeyadhost/kui/pull/72))
- OpenUI windows can inspect one VM task with `sys.task` or list tasks with `sys.tasks`. You can review a request to pause a task, resume it or change its rate. Discarding a request cancels the rest of its action list. (`53fb561`, [#66](https://github.com/zeyadhost/kui/pull/66))
- The offline guest and demo bridge share the desktop examples. Hardware plots heap use, Synth compares notes with concert A and Plasma lets you pause two traces. The libretro sample scores ten attempts at a drill. The Lua samples track flashcard retries and daily reading targets. (`8d4c571`, [#63](https://github.com/zeyadhost/kui/pull/63))
- The shared prompt shows how to refresh dashboard readings once a second and connect a text field to a named mutation. It asks for a plain window unless the user requests a kernel change. (`a7513ff`, [#64](https://github.com/zeyadhost/kui/pull/64))

### Fixed

- The 8260 driver restores both halves of the PCI address after reset and checks that DMA has stopped before reusing memory. **F1** distinguishes a missing DHCP offer from an ACK timeout or a refusal. (`8bf1003`, [#70](https://github.com/zeyadhost/kui/pull/70))
- Repeated regulatory notifications during a successful refresh no longer block an allowed join. The tray follows the lease, and **F1** shows where a Gateway request stopped. The 8260 transmit and poll buffers moved off the task’s kernel stack. (`493f6ba`, [#72](https://github.com/zeyadhost/kui/pull/72))
- The host paper tool now rejects malformed IPP replies and reports the job state alongside its ID. `make check-print-ippeve` compares the guest’s A4 raster with the host reference using a local IPP Everywhere emulator. (`5969b9a`, [#76](https://github.com/zeyadhost/kui/pull/76))
- Build scripts clean up incomplete downloads and preserve compiler arguments. Python test callbacks now capture the intended loop values. (`0a9816e`, [#74](https://github.com/zeyadhost/kui/pull/74))
- OpenUI actions could stop a task or change the system timer without asking. Both `@Run` and `@Syscall` now require fresh approval for every scheduler or timer edit. Replacing the task or its module invalidates a pending review. (`53fb561`, [#66](https://github.com/zeyadhost/kui/pull/66))
- The default `monid` search and `make monid-smoke` request only the receipt with `output=omit`. A large result list could previously hide the charge by exceeding the client's reply limit. (`94d5a7f`, [#62](https://github.com/zeyadhost/kui/pull/62))
- Demo edits use the installed revision of an app or widget, so the next edit can follow one you already accepted. (`8d4c571`, [#63](https://github.com/zeyadhost/kui/pull/63))
- The guest now waits up to 120 seconds per idle read for the first Nebius response chunk. Later reads keep the 60-second timeout. The guest never repeats the POST automatically. (`a7513ff`, [#64](https://github.com/zeyadhost/kui/pull/64))

## [0.3.0] - 2026-12-17

On 16 December, a Dell Latitude 5450 running `63b2a5c` sent its own boot log over Wi-Fi. Its Intel 8260 found the requested network on 5 GHz channel 40. Both firmware images reported ALIVE, the time event reached START and the access point replied with `assoc RX status=0 AID=1`. kui verified the M3 MIC during the WPA2 four-way handshake, sent M4 and installed the pairwise and group CCMP keys. DHCP assigned `10.28.182.96`.

The [archived record](docs/evidence/2026-12-16-wifi-online-latitude.md) contains 59 lines (2,941 bytes) stamped `2026-12-16T17:48:57.023Z`. It ends at the DHCP ACK. After the HTTPS upload, the laptop displayed `lab-log: online upload accepted (HTTP 201)`. The live feed keeps each record for 24 hours. (`73895e6`, [#56](https://github.com/zeyadhost/kui/pull/56))

### Added

- Open **Start → Gateway setup** and enter the eight-character code on your phone to pair the guest. Run and `gateway ask` stream replies directly over HTTPS. A writable persistent home keeps the sealed key across reboots. Unpaired guests can still use local examples or the QEMU serial bridge. (`fc32daf`, [#18](https://github.com/zeyadhost/kui/pull/18))
- Edit a bound `Input` with the desktop keyboard. Like `TextField`, it keeps the user's edits when the window redraws. (`e13c288`, [#47](https://github.com/zeyadhost/kui/pull/47))
- Use `@Upper`, `@Lower`, `@Len`, `@Round`, `@Join` and `@Contains` in value expressions. The Rust evaluator checks component names, required arguments, argument counts and supported prop types before drawing. (`144c049`, [#54](https://github.com/zeyadhost/kui/pull/54))
- Review proposed file writes, modules, syscall definitions, tasks and drivers in the window that requested them. **Enter** approves the exact batch on the last page. **Esc** discards it. kui logs the decision and skips batches you already approved. Theme changes apply immediately. (`7721158`, [#48](https://github.com/zeyadhost/kui/pull/48))
- Type `/resume` in Run to reopen the last completed window with its edited fields. kui saves a `]]>openui:` message at `/home/.kui-openui/latest`. A persistent home keeps it across reboots. Resuming fetches named queries again and skips the original kernel declarations. (`afcb60c`, [#49](https://github.com/zeyadhost/kui/pull/49))
- The desktop polls queued tools and exposes `status`, `data` and `error` to the window. Named queries keep their last value during refresh. When `@Run` finishes a mutation, success refreshes queries in dependency order and failure stops the remaining actions. ([#49](https://github.com/zeyadhost/kui/pull/49))
- Run `monid` in Terminal for one fixed-price tool call. The client reserves $0.002 per attempt against a shared $0.01 boot budget. The separate host check, `make monid-smoke`, can spend credit. (`29481f4`, [#30](https://github.com/zeyadhost/kui/pull/30))
- The 8260 lab checks the $0.000150 quote for `litescrape /github/releases` before reserving a slot for one call. A price change leaves the slot free. The receipt shows the quote beside the reported charge or **Unreported**. Offline results say **Saved capture**. Reopen the receipt with `/monid` and pass its eight-character code to `openui-paper --monid` on the host to print the same summary without another call. (`3bcdba0`, [#53](https://github.com/zeyadhost/kui/pull/53))
- Render a local `.oui` file in `openui-libretro` with kui's Compact controls, a 640×480 software framebuffer at 60 Hz, RetroPad navigation and keyboard editing. (`adee8e7`, [#50](https://github.com/zeyadhost/kui/pull/50))
- Run a subset of OpenUI in pure Lua 5.4 on an ANSI or ASCII terminal, or write a 256×144 XRGB8888 buffer for a kui surface. (`63b2a5c`, [#51](https://github.com/zeyadhost/kui/pull/51))
- Use the host tool `openui-paper` to rasterize a one-page receipt at 600 dpi with an eight-character base32 code. Save a PWG Raster file or send one IPP Print-Job. (`cf69110`, [#52](https://github.com/zeyadhost/kui/pull/52))
- **System → Clock** shows the raw RTC, desktop time and UTC. Set a session offset there or use Limine's `utc-offset=` and `rtc=` arguments. ([#19](https://github.com/zeyadhost/kui/pull/19))

### Intel 8260 lab

- Build the separate radio image with `make wifi-probe` and boot with `intel-wifi=probe`. On the [first Latitude run](assets/probe/latitude-5450-8260.png), `1065dd0` loaded both firmware images on `8086:24f3`, reported ALIVE twice, saw one beacon and stopped with DMA off. The probe now labels the firmware section mask explicitly. If it cannot confirm DMA shutdown, it holds the pages and halts. ([#21](https://github.com/zeyadhost/kui/pull/21), [#22](https://github.com/zeyadhost/kui/pull/22), [#24](https://github.com/zeyadhost/kui/pull/24))
- The plain probe tries Open System authentication and association with the strongest eligible AP. With `wifi-wpa2=prompt`, kui first matches the requested SSID across channels 1–11 and nine 5 GHz channels. A missing or incompatible network stops the attempt. The list shows up to eight rows. Only `wifi-ssid=show` reveals names and typo hints on the local screen and in F1 history. ([#31](https://github.com/zeyadhost/kui/pull/31), [#38](https://github.com/zeyadhost/kui/pull/38), [#39](https://github.com/zeyadhost/kui/pull/39))
- Enter the passphrase twice in hidden fields. Use 8–63 printable ASCII characters. Spaces count. You have three attempts in all, including one optional retry if the handshake fails. kui checks message 3 before sending message 4. The [Latitude transcript](assets/probe/latitude-5450-8260-wpa2.txt) on `05d857e` records M3 MIC verification and successful M4 transmission. That build stopped before key installation. ([#27](https://github.com/zeyadhost/kui/pull/27), [#28](https://github.com/zeyadhost/kui/pull/28), [#31](https://github.com/zeyadhost/kui/pull/31), [#40](https://github.com/zeyadhost/kui/pull/40))
- The driver now installs CCMP keys and verifies the encrypted DHCP OFFER and ACK. Build `8da3ff7` recorded a [matching ACK on the Latitude](assets/probe/latitude-5450-8260-dhcp.txt). Use `wifi-https=check` for one HTTPS HEAD request after DHCP. ([#41](https://github.com/zeyadhost/kui/pull/41), [#43](https://github.com/zeyadhost/kui/pull/43))
- Logs stay local by default. With `wifi-log=online`, kui sends one redacted HTTPS POST after DHCP and shows the HTTP status and recognized Pages reply. Run `python3 scripts/setup-lab-log.py` once to provision the encrypted lab vault. The guest asks for its unlock phrase. ([#44](https://github.com/zeyadhost/kui/pull/44))
- With `wifi-log=usb`, either probe entry can append to `KUIBOOT.LOG` on removable FAT32 media labelled `KUI-LOG`, even when booting from NVMe. The writer handles MBR and GPT and leaves the internal ESP alone. `make lab-usb` still builds a bootable stick. ([#29](https://github.com/zeyadhost/kui/pull/29), [#33](https://github.com/zeyadhost/kui/pull/33), [#37](https://github.com/zeyadhost/kui/pull/37))
- Probe mode keeps home in RAM and the saved Gateway vault offline. `wifi-gateway=pair` can use a session key for one fixed prompt. Experimental `intel-wifi=desktop` requires a tagged home volume and keeps the radio connected for one lease. A real Gateway reply on the Latitude remains unverified. (`bbff941`, [#55](https://github.com/zeyadhost/kui/pull/55))

### Changed

- OpenUI uses `root` when present, then falls back to the first `Window` in source order. Monitor shows a diagnostic code and byte offset. A broken stream can leave the last rendered view on screen as a read-only preview. (`b07ccae`, [#46](https://github.com/zeyadhost/kui/pull/46))
- The Rust parser accepts up to 32 KiB of source, 256 statements and 512 tokens per statement. Nesting is limited to 24 levels and the syntax tree to 2,048 nodes. Expansion beyond 128 KiB reports `budget-exceeded`. ([#46](https://github.com/zeyadhost/kui/pull/46), [#54](https://github.com/zeyadhost/kui/pull/54))
- The boot console follows new output. **F1** opens the last 512 display rows. **Up** and **Down** page through them, as do **Page Up** and **Page Down**. ([#36](https://github.com/zeyadhost/kui/pull/36), [#40](https://github.com/zeyadhost/kui/pull/40))
- Release checks compare the tagged build with the ISO, screenshots and checksums on GitHub before and after publication. The download guide links the ISO and verification instructions. ([#26](https://github.com/zeyadhost/kui/pull/26), [#35](https://github.com/zeyadhost/kui/pull/35))

### Fixed

- The 8260 waits for a matching START notification after a zero-status time-event reply. It logs the request and both firmware responses separately. On `ae6e3f7` the Latitude reported successful management TX, authentication and association with AID 1, then stopped with DMA off. ([#25](https://github.com/zeyadhost/kui/pull/25))
- If the radio transmits an authentication request but gets no matching reply within 500 ms, kui retries once. The console says whether any frames arrived during the wait. ([#55](https://github.com/zeyadhost/kui/pull/55))
- If no removable FAT32 volume matches `KUI-LOG`, the lab shows a red warning and serial diagnostics, then continues to the desktop. ([#34](https://github.com/zeyadhost/kui/pull/34))
- Gateway setup distinguishes adapter, link, DHCP, DNS, TLS and clock errors. Changing the desktop offset leaves HTTPS time alone on UTC firmware. (`1065dd0`, [#19](https://github.com/zeyadhost/kui/pull/19))
- Direct SDK calls to `wifi_open` initialize COM2 again. ([#23](https://github.com/zeyadhost/kui/pull/23))
- The QEMU viewer tests park the pointer outside both offline screenshot comparisons. ([#20](https://github.com/zeyadhost/kui/pull/20))

## [0.2.1] - 2026-12-13

### Performance

The QEMU host renderer now reads back only the rectangles that changed on the Vulkan desktop. On one Intel Core Ultra 5 135U machine, the horse scene went from about 19.6 FPS to 24.5 FPS with client arrays and 25.0 FPS with vertex buffers. These rates include transfers, GPU readback and window updates. They measure kui's own scene loop in QEMU. The test produced no native GPU result or upstream glmark2 score. (`a3a7937`, [#12](https://github.com/zeyadhost/kui/pull/12))

| Measurement | Full readback | Dirty rectangles | Change |
|---|---:|---:|---:|
| Scene frame time | 50.98 ms | 40.41 ms | −20.7% |
| Horse, client arrays | 19.55 FPS | 24.5 FPS | +25% |
| Horse, vertex buffers | 19.65 FPS | 25.0 FPS | +27% |
| Vulkan readback and publication | 18.38 ms | 1.60 ms | −91.3% |
| Transfers as a share of frame time | 45.9% | 17.0% | ≈29 percentage points lower |
| Renderer CPU use (one logical core = 100%) | 41.15% | 11.00% | −30.15 percentage points |

### Hardware evidence

On 2026-12-13, a Dell Latitude 5450 running `a3a7937` reported graphics IP 12.70, `GuC staged`, `WOPCM ok 832 KiB` and `GGTT busy 254P/0Z` for its Meteor Lake GPU (`8086:7d45`). The scan counted 254 present entries (`254P`) and a longest free run of zero entries (`0Z`), so the probe skipped the GGTT write, readback and restore. The CPU rendered the desktop. [System → Hardware photograph](https://github.com/zeyadhost/kui/blob/23b2b51fef622d43b6cedbcc0cafc6dce74ff927/assets/probe/meteor-lake-7d45-hardware.png) (`23b2b51`, [#13](https://github.com/zeyadhost/kui/pull/13))

### Networking

The experimental Intel I219-LM driver targets only `8086:550a` and skips neighbouring I219 IDs. It recovers the MAC address from firmware, bounds reset time, and uses MDIC to initialise the PHY and start autonegotiation. Separate 64-entry receive and transmit rings let the driver move packets without allocating memory. Boot diagnostics report the MAC, link and DHCP result. (`5108e10`, [#15](https://github.com/zeyadhost/kui/pull/15))

The driver passed host tests. Physical wired verification on the Latitude 5450 remains open in [#5](https://github.com/zeyadhost/kui/issues/5). Separately, `make check-dns` now covers e1000 alongside VirtIO and RTL8139 in QEMU.

### Desktop and docs

- Compact spaces desktop shortcuts 76 px apart. Generated windows show empty tables, count omitted rows and mark truncated text. Pending status labels and clipped Inter text use the same ellipsis. Rendering tests enforce the frame and spacing rules. (`121ff7e`, `e557578`)
- The rewritten guide ties design rules to measured behaviour. GitHub Actions runs desktop regression checks in software-only QEMU. (`6353d29`, `27101fe`)
- The README and social preview use the kui wordmark. The website moved to [zeyadhost/kui-website](https://github.com/zeyadhost/kui-website). (`58c8340`, [#9](https://github.com/zeyadhost/kui/pull/9), `4ffd34c`, [#10](https://github.com/zeyadhost/kui/pull/10), `6a06db4`, [#11](https://github.com/zeyadhost/kui/pull/11))

### Release assets

The [v0.2.1 release](https://github.com/zeyadhost/kui/releases/tag/v0.2.1) contains four files. The desktop PNG and the ZIP's Desktop, Start menu and Terminal screenshots were captured in QEMU from the published ISO after release.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `kui-v0.2.1-captures.zip` | 139,855 | `cb71b4a442764d6cfbb40181dfd91add3dcfe108eacc9794ed752ebdbabcb1f4` |
| `kui-v0.2.1-desktop.png` | 49,340 | `25e551d6ae7b1beea863b4282577f83cf62fdf19fd042940a69551c8e4c55107` |
| `kui-v0.2.1-x86_64.iso` | 28,315,648 | `d6ef259e9d62adca7e0333ce9abc5abd7c40c2aa8f8ec8c8a93263094e5e046f` |
| `SHA256SUMS` | 267 | Checksums for the three files above |

Save `SHA256SUMS` beside the ISO and run `sha256sum -c --ignore-missing SHA256SUMS`. Look for `kui-v0.2.1-x86_64.iso: OK`.

## [0.2.0] - 2026-12-12

The boot ISO grew from 5.35 MB to 28.30 MB. The sources, licenses and build inputs in `/userspace-source` total 14.75 MB. That includes the 9.37 MB glmark2 archive with the models. The guest SDK adds 3.92 MB, the program archive 1.45 MB and Intel firmware 0.32 MB. The data disk remains optional.

### Added

- Compact now uses a teal desktop, adapted Carbon icons and shared focus, selection and error styles. Start has a single column, keyboard navigation and separate icons for each power action. Classic remains available in Limine.
- Graphical Files shows hover, press, focus and selection states. The guest SDK includes its icon masks.
- System → Hardware shows the Meteor Lake probe results. The optional diagnostics read WOPCM and scan the root GuC slot. The probe tests a single GGTT entry only if it finds enough consecutive zero entries for the entire GuC upload. DMA and native GPU execution remain disabled.
- Host GPU acceleration for QEMU is limited to the VM. The optional helper uses Vulkan for desktop composition and OpenGL ES 2 for triangles over a private shared-memory device. Rendering falls back to the CPU. The kui demo draws glmark2 2023.01 models using client arrays and vertex buffers. Its FPS measures the kui demo alone.
- The Ring 3 window manager handles hit testing, resizing and visible regions. If it exits, the desktop keeps its windows and starts another instance.
- Use the interactive BusyBox shell and TinyCC in the guest. Install programs from signed package catalogs and run them offline.
- Run a dynamically linked PIE with `dyncheck` or restart a failed program with `supervise /bin/PROGRAM`.
- Linux programs can fork, exec, wait for children, handle signals, start shared-memory threads, duplicate descriptors and exchange messages through local socket pairs or private queues.
- Added demand allocation, copy-on-write memory, anonymous page protection, thread-local storage, futex waits and x87/SSE context switching.
- Open Terminal from Start or press F3. Run static Linux programs from the data disk, build pipelines of up to 16 stages, redirect output to temporary files and manage background jobs. The userspace shell supports history and tab completion. Interactive programs receive typed lines and stream output as they run. Ctrl+C interrupts the foreground job and Ctrl+D sends EOF on an empty line.
- Pipe a file into a separate Linux process with `/linux /data/server.log | words` or `| lines` in Run. Only the file reader receives access to the source file.
- Run `/linux /data/server.log` to preview a file offline. Static Linux programs can open, read, seek and close the one file named at launch. Use `--include` when building a data image to add your own files.
- Static Linux programs can allocate and release private, non-executable memory per process with anonymous `mmap` and `munmap`.
- Choose a log or CSV from a read-only data disk in Start → Open file. Review the exact file before installing a searchable log viewer or a filterable CSV table. Only the file type goes to OpenUI.
- Reopen viewers from Start → Apps without the bridge. kui remembers filters and asks for a new grant if the disk or file changes. Removing a viewer leaves the file alone.

### Changed

- kui sizes its kernel heap at boot, uses multiple regions of available RAM for pages, and grows the task table from four slots to as many as 256. Secondary CPUs run framebuffer jobs and bounded native user tasks, then halt until the next work interrupt. Legacy interrupts use I/O APIC routing with a PIC fallback.
- The setup guide covers booting the ISO and running demo, live or offline sessions.
- The ISO now includes the Inter source URL, checksum, and tool versions in `source.json`.
- The ISO carries the unmodified Intel GuC 70.53.0 firmware with its own license and source metadata.

### Fixed

- Shutdown prepares ACPI wake events before entering S5. QEMU checks distinguish shutdown from reset. Physical shutdown still needs confirmation.
- Clarified the test described in `0071916`. Only the WOPCM inputs model the register values. GGTT readback and restoration use a RAM-backed shadow table.

## [0.1.0] - 2026-12-11

### Added

- Published a bootable x86-64 ISO for BIOS and UEFI. Limine offers a Classic desktop with the original frames, controls, and bitmap font.
- OpenUI can install panels that pass input and supported arguments to static Linux executables and show their output and exit status. Saved panels work with the bridge offline.

### Changed

- Compact became the default desktop, with flat window frames, a 36 px taskbar, shared controls, and Papirus icons. Interface text uses 13 px Inter Regular and Semibold. Consoles and logs keep the bitmap monospace font.
- System shows live overview, process, network, hardware, and widget pages. Tables preserve their selection and scroll position during refresh. Hardware Report opens from the Hardware page.
- Compact tabs join the selected page. Blocked Run requests show feedback beside the command field, and generated windows put Save above the status strip.
- Event Recorder distinguishes process faults, recoveries, and desktop restarts.

### Fixed

- Compact tables keep descenders visible. Text fields align the caret, selection, and horizontal scrolling with the displayed glyphs.
- In Compact Run, Enter submits and Esc cancels. Keyboard focus is distinct from the default action, and the resize grip and separate action targets remain usable in narrow windows.

[Unreleased]: https://github.com/zeyadhost/kui/compare/v0.5.0...main
[0.5.0]: https://github.com/zeyadhost/kui/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/zeyadhost/kui/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/zeyadhost/kui/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/zeyadhost/kui/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/zeyadhost/kui/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/zeyadhost/kui/releases/tag/v0.1.0
