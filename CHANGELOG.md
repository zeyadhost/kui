# Changelog

Notable changes to kui follow [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Pipe a file into a separate Linux process with `/linux /data/server.log | words` or `| lines` in Run. Only the file reader receives access to the source file.
- Run `/linux /data/server.log` to preview a file offline. Static Linux programs can open, read, seek and close the one file named at launch. Use `--include` when building a data image to add your own files.
- Static Linux programs can allocate and release up to 2 MiB of private, non-executable memory per process with anonymous `mmap` and `munmap`.
- Choose a log or CSV from a read-only data disk in Start → Open file. Review the exact file before installing a searchable log viewer or a filterable CSV table. Only the file type goes to OpenUI.
- Reopen viewers from Start → Apps without the bridge. kui remembers filters and asks for a new grant if the disk or file changes. Removing a viewer leaves the file alone.

### Changed

- kui sizes its kernel heap at boot, uses multiple regions of available RAM for pages, and grows the task table from four slots to as many as 256. Idle secondary CPUs now halt while the boot CPU schedules processes.
- Shortened the setup guide for trying the ISO and running demo, live, or offline sessions.
- The ISO now includes the Inter source URL, checksum, and tool versions in `source.json`.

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

[Unreleased]: https://github.com/zeyadhost/kui/compare/v0.1.0...main
[0.1.0]: https://github.com/zeyadhost/kui/releases/tag/v0.1.0
