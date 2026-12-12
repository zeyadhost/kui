# Changelog

Notable changes to kui follow [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.2.0] - 2026-12-12

The boot ISO grew from 5.35 MB to 28.30 MB. Bundled sources, licenses and build inputs in `/userspace-source` account for 14.75 MB, including 9.37 MB for the glmark2 archive. The guest SDK adds 3.92 MB, the program archive 1.45 MB and Intel firmware 0.32 MB. These files ship on the ISO. A separate data disk is optional.

### Added

- Compact now uses a teal desktop, adapted Carbon icons and shared focus, selection and error styles. Start has a single column, keyboard navigation and separate icons for each power action. Classic remains available in Limine.
- Graphical Files shows hover, press, focus and selection states. The guest SDK includes its icon masks.
- Added native Meteor Lake discovery, GuC parsing, GGTT/DMA planning, pinned RAM staging, and explicitly gated WOPCM and one-entry GGTT readback/restore probes with results in System → Hardware. The default boot performs no forcewake or GGTT writes; DMA and native execution remain disabled.
- Added optional host Vulkan desktop composition and OpenGL ES 2 triangle rendering over a private QEMU shared-memory device, with automatic CPU fallback. The kui demo draws glmark2 2023.01 models using client arrays and vertex buffers. Its FPS measures the kui demo alone.
- The Ring 3 window manager handles hit testing, resizing and visible regions. If it exits, the desktop keeps its windows and starts another instance.
- Added an interactive BusyBox shell, TinyCC in the guest, signed package catalogs and offline use of installed programs.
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
- Shortened the setup guide for trying the ISO and running demo, live, or offline sessions.
- The ISO now includes the Inter source URL, checksum, and tool versions in `source.json`.
- The ISO carries the unmodified Intel GuC 70.53.0 firmware with its own license and source metadata.

### Fixed

- Prepare ACPI wake events before entering S5. QEMU checks distinguish shutdown from reset. Physical shutdown still needs confirmation.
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

[Unreleased]: https://github.com/zeyadhost/kui/compare/v0.2.0...main
[0.2.0]: https://github.com/zeyadhost/kui/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/zeyadhost/kui/releases/tag/v0.1.0
