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

These checks cover Compact at native resolution. Dimensions are framebuffer pixels. The colour tokens describe the default palette. Classic and custom palettes retain their own colours.

Run `make check` for [framebuffer tests](tests/framebuffer.rs), [icon tests](kernel/src/gfx/icons/tests.rs) and the [Files client probe](tests/files-selection.c). Run `make check-desktop` for the QEMU captures. [CI](.github/workflows/check.yml) runs both sets. A capture name identifies the scene under test.

## Rules

1. **Surfaces.** A window has a single 1 px perimeter in `muted`. The next pixel inward belongs to the title or surface. The pixel outside stays untouched. The title background uses one fill per state. Default chrome, controls and Files share the tokens above.
   [controls.rs](kernel/src/gfx/controls.rs) and [win95.rs](kernel/src/gfx/win95.rs) · `compact_window_has_one_pixel_perimeter()`, `workbench_palette_and_metrics_follow_design_without_recolouring_classic_or_custom()`.

2. **Type and spacing.** A 16 px mask in a 28 px title or menu row has 6 px above and below its box. Measure the mask origin, including transparent rows. Use 16 px Inter lines, a 4 px unit, an 8 px action gap and 12 px dialog padding. Reserve one U+2026 glyph (…) for clipped Inter text. Pending Compact window and status labels use the same glyph. The 8×16 bitmap fallback uses up to two periods.
   [typography.rs](kernel/src/gfx/typography.rs), [framebuffer.rs](kernel/src/gfx/framebuffer.rs), [win95.rs](kernel/src/gfx/win95.rs), [mod.rs](kernel/src/os/mod.rs) and [launcher.rs](kernel/src/os/launcher.rs) · `compact_title_centres_the_run_mask_in_28_pixels()`, `compact_atlas_fits_the_line_and_preserves_digit_alignment()`, `clipped_labels_reserve_the_suffix_and_restore_the_parent_clip()`, [check-start.py](scripts/check-start.py) and [check-generated.py](scripts/check-generated.py) capture `loading`.

3. **Control states.** Row fill precedence is disabled, pressed, selected, hovered, rest. Keyboard focus adds a separate 2 px accent outline. A disabled control reports no hover, press or focus. A press outside the visible clip does not count.
   [controls.rs](kernel/src/gfx/controls.rs), [files.rs](kernel/src/os/files.rs) and [system_inspector.rs](kernel/src/os/system_inspector.rs) · `focus_and_selection_are_independent_and_buttons_show_input_precedence()`, `disabled_and_clipped_controls_do_not_accept_pointer_state()`.

4. **Frames.** Use a 28 px title band and 28×28 caption targets. Each caption draws in a centred 10×10 box. Minimize uses a 10×2 bar, maximize a 10×10 outline, restore two overlapping 7×7 outlines and close two diagonals. Maximized windows have no resize grip.
   [win95.rs](kernel/src/gfx/win95.rs) · `title_hits_resize_corner_and_run_actions_fit_the_frame()`.

5. **Desktop and taskbar.** The five default 32 px shortcut boxes start at y = 10 + 76 × row. Rows 2 through 29 contain the ink, starting at y = 12, 88, 164, 240 and 316. Labels start 35 px below the box origin. The first Inter ink is 3 px below the label origin. The 36 px taskbar has a single top rule. Active tasks keep a 2 px underline while pressed. Start uses `press` while held and `selection` while open.
   [desktop.rs](kernel/src/os/desktop.rs) and [win95.rs](kernel/src/gfx/win95.rs) · `default_shortcuts_share_visible_bounds()`, `task_indicator_survives_press_and_hover_has_no_box()`, [check-start.py](scripts/check-start.py) captures `00-desktop` through `02-start-open`.

6. **Start.** At 1280×720 use one 288 px column, 4 px margins, 28 px rows and 8 px group gaps. Down advances one command. Back restores the parent selection. Release over the original entry to activate it. Use the 16 px masks named below.
   [launcher.rs](kernel/src/os/launcher.rs) and [mod.rs](kernel/src/os/mod.rs) · [check-start.py](scripts/check-start.py) captures `02-start-open` through `17-escape-closed`.

7. **Symbols.** Match the 16 px and 32 px Carbon-derived masks pixel for pixel. Write only the ink within the clip. Use [build-carbon.py](scripts/build-carbon.py) to regenerate them and `python3 scripts/build-carbon.py --check` to verify the assets.
   [icons.rs](kernel/src/gfx/icons.rs) · `compact_symbols_use_only_ink_and_preserve_the_clip()`, `small_prompt_cursor_power_stem_and_paired_chevrons_survive()`, `classic_pack_still_ends_at_activity_in_both_sizes()`.

8. **Dialogs and feedback.** Paired actions are equal in width and 28 px high. The gap is exactly 8 px. If the entire row is narrower than 8 px, both widths are zero and the gap occupies the row. Reserve a full 16 px feedback line in Run. Failures use the 16 px `Error` mask in `error`. About uses `surface`.
   [system_windows.rs](kernel/src/os/system_windows.rs), [desktop.rs](kernel/src/os/desktop.rs) and [controls.rs](kernel/src/gfx/controls.rs) · `dialog_buttons_are_equal_and_fit_even_when_narrow()`, `title_hits_resize_corner_and_run_actions_fit_the_frame()`, [check-start.py](scripts/check-start.py) captures `18-about` and `19-run-error`.

9. **Files.** A graphical Files row is 20 px high. The selected row uses `selection` with a separate 2 px `accent` outline for keyboard focus. The Open file picker uses the same selection fill. Empty directories disable Copy. Releasing New dir over Sort cancels the press.
   [files-window.h](userspace/files-window.h), [surface.rs](kernel/src/os/surface.rs) and [files.rs](kernel/src/os/files.rs) · `selected_file_uses_selection_instead_of_primary()`, [check-files.py](scripts/check-files.py) captures `empty`, `disabled`, `cancelled`, `focused` and `row-press`, [check-viewers.py](scripts/check-viewers.py) capture `02-grant`.

10. **Generated windows.** Reserve a 28 px Save row and an 8 px gap outside the completed tool body. The loading state has no Save action. The table below covers the captured states.
    [renderer.rs](kernel/src/ui/renderer.rs), [desktop.rs](kernel/src/os/desktop.rs) and [controls.rs](kernel/src/gfx/controls.rs) · `generated_tables_reserve_a_full_continuation_line_without_overflow()`, [check-generated.py](scripts/check-generated.py) captures `loading`, `generated` and `status`.

    | State | Visible result |
    | --- | --- |
    | Waiting for a root | “Building window…” in the body and “Streaming…” in the status line. |
    | Empty table | “No rows” fits on a 20 px line with or without column headers. |
    | Overflowing table | At most five data rows. Reserve a complete line for the omitted count if one fits. |
    | Long Text node | When six lines fit and more remain, end the sixth with an ellipsis. |
    | Callout | Draw a 3 px bar and 16 px mask beside the title and explanation. Success uses `Info`, warning uses `Warning` and error uses `Error`. Each foreground must reach 4.5:1 against the painted `chrome` background. |

## Never in Compact

| Prohibition | Build check |
| --- | --- |
| 1. Never substitute text such as `>`, `<`, `x` or `_` for `ChevronRight`, `ChevronLeft` or the four caption drawings. | Rules 4 and 6 compare the exact pixels. |
| 2. Never interchange `Apps`, `App` and `Folder` on Apps, Examples and Open file, or `Power`, `Restart` and `RestartDesktop` on the power commands. | Rule 6 compares [the named masks](kernel/src/gfx/icons/carbon.rs) using [compact_pixels.py](scripts/compact_pixels.py). |
| 3. Never replace a 16 px mask with a scaled 32 px image or font glyph that changes its pixels. | Rule 7 compares both native sizes. |
| 4. Never add a second frame edge, a title gradient or a black shadow under the five default desktop labels. | Rule 1 checks the perimeter and title. Rule 5 checks `00-desktop`. |
| 5. Never fill a selected file with the resting primary button colour. Its interior equals `selection` and differs from `accent`. | Rule 9 compares the client, picker and primary action. |
| 6. Never erase the keyboard outline on Terminal when the pointer moves to Apps. | Rule 6 checks `05-apps-hover`. |
| 7. Never open Apps on pointer-down or after a drag to Examples. | Rule 6 checks `06-apps-press` and `07-cancel-on-examples`. |
| 8. Never use colour alone for Run failures or for warning and error callouts. Use the 16 px mask in rule 8 or 10. | `19-run-error`, `generated` and `status`. |
| 9. Never accept a disabled press or a press outside the clip. | Rule 3 checks input state. Rule 9 checks disabled Copy. |
| 10. Never treat an empty table as loading or consume the last complete line when a continuation count is needed. | Rule 10 checks table geometry and both empty-table cases in `generated`. |

## Judgement

Review whether labels explain the consequence of a destructive action and whether an unfamiliar icon fits its command. A pixel comparison cannot establish either. Check the layout at unusual screen sizes by eye as well.
