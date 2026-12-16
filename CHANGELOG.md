# Changelog

Notable changes to kui follow [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Page through F1 boot history with Up and Down. Page Up and Page Down still work.

- Add `wifi-log=online` for one authenticated, redacted HTTPS upload after a WPA2 lab lease. Provision a separate encrypted lab vault once with `python3 scripts/setup-lab-log.py`. The guest asks only for its unlock phrase and displays the HTTP status and recognized Pages JSON. The default is local history.
- With `wifi-log=usb`, both 8260 lab entries append redacted records to `KUIBOOT.LOG` on a removable FAT32 volume labelled `KUI-LOG`, even when booting from NVMe. The optional `make lab-usb` image still works. The internal ESP stays untouched. An unconfirmed DMA stop still halts before USB starts.

- Call one fixed-price Monid tool from Terminal with `monid`. The guest caps requests at $0.002 and reserves up to $0.01 per boot. The separate `make monid-smoke` host check can spend credit.
- Pair an OpenUI Gateway key from a phone in **Start → Gateway setup**. Run and `gateway ask` can stream OpenUI directly over guest HTTPS. The sealed vault persists with a writable home disk. Unpaired guests can use local examples or the QEMU serial bridge.
- Record the [Latitude 5450 probe](assets/probe/latitude-5450-8260.png) on `1065dd0`. The Intel 8260 (`8086:24f3`) loaded both firmware images, reported ALIVE twice, saw one beacon and stopped with DMA off. Label the firmware section mask explicitly.
- Extend the opt-in `make wifi-probe` image. With `intel-wifi=probe`, the lab now attempts Open System authentication and association with the strongest eligible AP after one passive scan.
- **System → Clock** shows the raw RTC, desktop time and UTC. Set a session offset there or use Limine’s `utc-offset=` and `rtc=` arguments.

### Fixed

- Lab boots with `wifi-log=usb` show a red warning and serial diagnostics when no removable FAT32 volume matches `KUI-LOG`. The desktop still starts.
- The opt-in Intel 8260 probe now waits for the matching START notification after a zero-status time-event reply. It logs the request fields and both firmware responses separately. The Latitude on `ae6e3f7` reported successful management TX, Open System status zero, association status zero with AID 1 and DMA off.
- Add `wifi-wpa2=prompt` to the 8260 lab entry for an optional WPA2-PSK/CCMP four-way exchange. The hidden keyboard prompt asks for the passphrase twice (8–63 printable ASCII characters, including spaces). Three entry attempts cover local corrections and one optional retry after a failed handshake. The probe checks message 3 before sending message 4. The [Latitude 5450 transcript](assets/probe/latitude-5450-8260-wpa2.txt) records a verified message 3 MIC and successful message 4 transmission on `05d857e`. That build stopped before installing keys.
- Extend the WPA2 lab with 8260 hardware CCMP commands and one DHCP DISCOVER, OFFER, REQUEST and ACK exchange. Only a matching ACK reports an address. The lab leaves desktop networking unchanged. Build `8da3ff7` received a [verified DHCP ACK](assets/probe/latitude-5450-8260-dhcp.txt) over CCMP on the Latitude 5450.
- Add `wifi-https=check` to the WPA2 lab for one bounded HTTPS request after DHCP. Physical HTTPS verification remains open.
- Match the requested SSID before ranking eligible 8260 access points in the WPA2 lab. Show up to eight names locally and log channel, signal and match status without network identifiers. A missing or incompatible network stops the probe before authentication.
- Gateway pairing reports adapter, link, DHCP, DNS, TLS and date errors separately. A desktop offset leaves HTTPS time unchanged on UTC firmware.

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

[Unreleased]: https://github.com/zeyadhost/kui/compare/v0.2.1...main
[0.2.1]: https://github.com/zeyadhost/kui/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/zeyadhost/kui/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/zeyadhost/kui/releases/tag/v0.1.0
