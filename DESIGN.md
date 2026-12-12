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
  shortcut_pitch: 76
---

# Teal workbench

These rules apply to Compact at native resolution. All lengths are framebuffer pixels. The colour values describe the default palette. Classic and user palettes keep their own colours.

Run `make check` for the [framebuffer tests](tests/framebuffer.rs) and [icon tests](kernel/src/gfx/icons/tests.rs). Run `make check-desktop` for the QEMU interaction checks linked below. Test names refer to Rust functions. Quoted capture names refer to QEMU snapshots.

## Rules

1. **Surfaces.** Fill square rectangles at integer coordinates. Use one solid title colour per window state and a single 1 px perimeter. Keep the default chrome, content and Files colours in sync with the tokens above.
   [controls.rs](kernel/src/gfx/controls.rs) and [win95.rs](kernel/src/gfx/win95.rs) · `workbench_palette_and_metrics_follow_design_without_recolouring_classic_or_custom()`.

2. **Type and spacing.** Use Inter advances to fit interface text into 16 px lines. Use JetBrains Mono for terminal cells and the 8×16 bitmap for the early console and Files. Start with a 4 px unit, 8 px gaps and 12 px dialog padding. Centre 16 px symbols in 28 px rows with 6 px above and below. Reserve space for an ellipsis before drawing a clipped label. The bitmap fallback uses up to two periods.
   [typography.rs](kernel/src/gfx/typography.rs) and [framebuffer.rs](kernel/src/gfx/framebuffer.rs) · `compact_atlas_fits_the_line_and_preserves_digit_alignment()`, `clipped_labels_reserve_the_suffix_and_restore_the_parent_clip()`.

3. **Control states.** For row fill, check disabled first, then held, selected, hovered and rest. Draw a separate 2 px accent outline for keyboard focus. Disabled controls ignore focus and pointer input. A press starts inside the visible hit rectangle and cancels outside it.
   [controls.rs](kernel/src/gfx/controls.rs), [files.rs](kernel/src/os/files.rs) and [system_inspector.rs](kernel/src/os/system_inspector.rs) · `focus_and_selection_are_independent_and_buttons_show_input_precedence()`, `disabled_and_clipped_controls_do_not_accept_pointer_state()`.

4. **Frames.** Use a 28 px title band and 28×28 caption targets. Paint each glyph inside its own hit rectangle. Maximizing replaces the maximize glyph with restore and removes the resize grip.
   [win95.rs](kernel/src/gfx/win95.rs) · `title_hits_resize_corner_and_run_actions_fit_the_frame()`.

5. **Desktop and taskbar.** Place 32 px shortcut boxes at y = 10 + 76 × row. The five default masks occupy rows 2 through 29 inclusive, so the first ink appears at y = 12, 88, 164, 240 and 316. Labels start 35 px below the box origin. Use a 36 px taskbar with one top rule, a 2 px active underline, muted minimized tasks and one divider before the tray. Start shows press while held and selection while open.
   [desktop.rs](kernel/src/os/desktop.rs) and [win95.rs](kernel/src/gfx/win95.rs) · `default_shortcuts_share_visible_bounds()`, `task_indicator_survives_press_and_hover_has_no_box()`, [check-start.py](scripts/check-start.py) captures `00-desktop` through `02-start-open`.

6. **Start.** Use one 288 px column, 4 px margins and 28 px rows. Clamp width to the work area. Drop 8 px group gaps before scrolling. Down advances one visible command. Back restores the parent selection. Release over the original entry to activate it. Use paired 16 px chevrons and three distinct power symbols.
   [launcher.rs](kernel/src/os/launcher.rs) and [mod.rs](kernel/src/os/mod.rs) · [check-start.py](scripts/check-start.py) captures `02-start-open` through `17-escape-closed`.

7. **Symbols.** Use the reviewed 16 px and 32 px Carbon-derived masks. Set only ink pixels, leaving the destination fill and clip intact. Regenerate with [build-carbon.py](scripts/build-carbon.py) and verify with `python3 scripts/build-carbon.py --check`.
   [icons.rs](kernel/src/gfx/icons.rs) · `compact_symbols_use_only_ink_and_preserve_the_clip()`, `small_prompt_cursor_power_stem_and_paired_chevrons_survive()`, `classic_pack_still_ends_at_activity_in_both_sizes()`.

8. **Dialogs and feedback.** Keep paired actions 28 px high, equal in width, with an 8 px gap. Run reserves a full 16 px feedback line above the actions. Use the error symbol and error ink for failure, the information symbol for a pending bridge, and a text explanation for both. Keep About on the standard surface.
   [system_windows.rs](kernel/src/os/system_windows.rs), [desktop.rs](kernel/src/os/desktop.rs) and [controls.rs](kernel/src/gfx/controls.rs) · `dialog_buttons_are_equal_and_fit_even_when_narrow()`, [check-start.py](scripts/check-start.py) captures `18-about` and `19-run-error`.

9. **Files.** Use 20 px list rows with the same selection fill and 2 px focus outline as the shell. Use identical toolbar rectangles for paint and input. Empty directories disable operations that require a selected file. Filtered viewers report “No matching rows” and page long results with Prev and Next.
   [files-window.h](userspace/files-window.h), [surface.rs](kernel/src/os/surface.rs) and [files.rs](kernel/src/os/files.rs) · [check-files.py](scripts/check-files.py) captures `empty`, `disabled`, `cancelled`, `focused` and `row-press`, plus [check-viewers.py](scripts/check-viewers.py).

10. **Generated windows.** Clip drawing and hit targets to the same parent bounds. Use native control states. Keep Save outside the generated body. Reserve its 28 px action row and 8 px gap only when a completed tool can be shown.
    [renderer.rs](kernel/src/ui/renderer.rs), [desktop.rs](kernel/src/os/desktop.rs) and [controls.rs](kernel/src/gfx/controls.rs) · `generated_tables_reserve_a_full_continuation_line_without_overflow()`, [check-generated.py](scripts/check-generated.py).

    | State | Visible result |
    | --- | --- |
    | Waiting for a root | Show “Building window...” and “Streaming...” during the stream. Keep Save unavailable. |
    | Missing canvas module | Name the module inside the canvas bounds. |
    | Empty table | Keep supplied headers and show “No rows” on one complete 20 px line. An empty column list uses the same message without a header. |
    | More rows than fit | Show up to five data rows. Reserve the last complete line for the omitted count. |
    | Long text | Fit up to six complete lines in a Text node. End the last visible line with an ellipsis when lines remain. |
    | Error or warning | Use a 3 px status bar, matching 16 px error or warning mask, title and explanation. |

## Never in Compact

- Never draw a character such as `>`, `<`, `x` or `_` as a navigation or window icon. Shell syntax and text content remain literal.
- Never use the same folder or power symbol for unrelated commands.
- Never scale a 32 px mask down at runtime or use a font fallback for a missing icon.
- Never add Classic bevels, gradients or label shadows to Compact controls.
- Never use the primary action style to mark a selected file.
- Never erase keyboard focus when the pointer moves.
- Never activate a menu command on pointer-down or after dragging to another row.
- Never use colour alone to distinguish a destructive action or a failure.
- Never leave a clipped or disabled control clickable outside its visible, enabled area.
- Never present an empty result as a pending request or silently drop rows that have room for a count.
