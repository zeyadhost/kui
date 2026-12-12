---
name: Teal workbench
scope: Compact
colour:
  desktop: "#126864"
  chrome: "#DFE9E8"
  surface: "#EDF3F2"
  field: "#FFFFFF"
  title: "#254B50"
  inactive_title: "#D5E2E1"
  title_ink: "#F6FCFA"
  ink: "#172F33"
  muted: "#475F62"
  border: "#748A8C"
  divider: "#BACDCC"
  accent: "#006C65"
  selection: "#B9E4DB"
  hover: "#D5EEE8"
  press: "#9BD6CA"
  error: "#A03535"
  success: "#236542"
  warning: "#875100"
type:
  interface: Inter
  terminal: JetBrains Mono
  bitmap_cell: [8, 16]
  line: 16
spacing:
  unit: 4
  gap: 8
  dialog: 12
  menu_row: 28
  menu_width: 288
  title: 28
  taskbar: 36
  action: 28
  focus: 2
  symbol: 16
  shortcut: 32
---

# Teal workbench

A meter made with OpenUI should belong beside the clock. A file should look selected the same way in any window. Reserve strong colour for meaning and let the shape of a symbol carry the action.

1. **Scope and colour.** Default Compact chrome and content share the ink, accent and state colours above. The darker title marks the active window. Keep user palettes and Classic independent. Use opaque, square surfaces and integer coordinates. Enforced by [controls.rs](kernel/src/gfx/controls.rs) and [win95.rs](kernel/src/gfx/win95.rs).
2. **Type and spacing.** Use measured interface text for labels, fixed cells for technical output and the bitmap face where the client requires it. Align controls on a four-pixel rhythm, with one-pixel rules and optical centring for glyphs. Keep text clipped inside its bounds, including in the 8×16 fallback. Enforced by [typography.rs](kernel/src/gfx/typography.rs), [framebuffer.rs](kernel/src/gfx/framebuffer.rs) and [controls.rs](kernel/src/gfx/controls.rs).
3. **Control states.** A selected row gets a persistent fill. Keyboard focus has an independent two-pixel outline where space permits. Hover is lighter than a held press. Disabled controls ignore all three input states. Reserve primary and destructive styling for commands. Enforced by [controls.rs](kernel/src/gfx/controls.rs), [files.rs](kernel/src/os/files.rs) and [system_inspector.rs](kernel/src/os/system_inspector.rs).
4. **Frames.** Use a solid title band and a single perimeter. Caption glyphs and hit rectangles agree. A quiet corner mark identifies the resize target. Keep distinct maximize and restore glyphs. Enforced by [win95.rs](kernel/src/gfx/win95.rs).
5. **Desktop and taskbar.** Draw shortcuts without hard label shadows. Use a single top rule, a persistent active task underline, muted minimized tasks and an unboxed tray separated by one divider. The Start button distinguishes an open menu from a held press. Enforced by [desktop.rs](kernel/src/os/desktop.rs) and [win95.rs](kernel/src/gfx/win95.rs).
6. **Start.** Use a single vertical list with stable width across pages, constrained to the work area. Keyboard traversal follows visual order. Draw paired directional symbols and restore the parent selection on Back. Activate a pointer command on release over its original target. Power, restart and desktop restart each have their own silhouette. Enforced by [launcher.rs](kernel/src/os/launcher.rs) and [mod.rs](kernel/src/os/mod.rs).
7. **Symbols.** Use reviewed Carbon-derived masks at actual 16 and 32 px sizes in Compact. Hand-fit missing small glyphs. Tint small symbols with foreground or semantic ink, and use the larger silhouettes for app identity. Preserve Classic pack loading and its fallback. Enforced by [icons.rs](kernel/src/gfx/icons.rs) and [win95.rs](kernel/src/gfx/win95.rs).
8. **Dialogs and status.** Use common padding, aligned actions and a bounded layout. Keep About on the standard surface. Show errors with a distinct symbol and meaningful text. Keep raw terminal output separate. Enforced by [system_windows.rs](kernel/src/os/system_windows.rs), [desktop.rs](kernel/src/os/desktop.rs), [controls.rs](kernel/src/gfx/controls.rs) and [renderer.rs](kernel/src/ui/renderer.rs).
9. **Files.** Mirror the Compact palette and row states in the graphical client. The toolbar gives pointer feedback and uses the same rectangles for painting and activation. Keep file names on the client's 8×16 grid. Enforced by [files-window.h](userspace/files-window.h) and [surface.rs](kernel/src/os/surface.rs).
10. **Generated content.** Use the same controls for native and generated actions. Show a continuation cue for omitted table rows and preserve explicit viewer paging. Enforced by [renderer.rs](kernel/src/ui/renderer.rs) and [files.rs](kernel/src/os/files.rs).
