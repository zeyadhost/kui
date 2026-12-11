# Changelog

This file records notable user-facing changes to kui. It follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Limine offers a Classic desktop entry with the original window frames, controls, and bitmap type.
- OpenUI can install a panel that passes text and supported arguments to a static Linux executable and displays its output and exit status. Installed panels can run with the AI bridge disconnected.

### Changed

- Compact is the default desktop, with flat window frames, a 36 px taskbar, shared native and OpenUI controls, and Papirus icons.
- Compact uses 13 px Inter Regular and Semibold for interface text. Consoles and logs keep the bitmap monospace font.
- Compact System is now a native inspector with live overview, process, network, hardware, and widget pages. Tables keep their selection and scroll position during refresh, and Hardware Report opens from the Hardware page.
- Compact tabs form a continuous strip with the selected tab joined to its page.
- Compact Run uses a Run button and shows feedback about blocked requests beside the command field.
- Save in Compact generated windows sits in an action row above the status strip.
- Event Recorder distinguishes process faults, recoveries, and desktop restarts.

### Fixed

- Compact tables keep descenders visible on alternating rows.
- Compact text fields align the caret, selection, and horizontal scrolling with glyph positions.
- Enter runs the current command in Compact Run, and Esc cancels the dialog. Focus and default-action styling are distinct.
- Compact Run keeps its resize grip without a status strip, and its action targets stay separate as the window narrows.
